//! Wait for requested file measurements while continuing transport service.
use crate::{
    assets::{parse_manifest, AssetSource, Assets, ManifestEntry},
    client::{CancellationToken, ClientEvent, Events},
};
use anyhow::{bail, ensure, Result};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

pub(super) fn service(
    session: &mut dyn eq_network_transport::Transport,
    packets: &mut std::collections::VecDeque<crate::transport::Application>,
    deadline: Instant,
) -> Result<()> {
    ensure!(Instant::now() < deadline, "world handshake timed out");
    if let Some(packet) = session.receive()? {
        ensure!(
            packets.len() < 1024
                && packets
                    .iter()
                    .map(|packet| packet.body.len())
                    .sum::<usize>()
                    + packet.body.len()
                    <= 8 * 1024 * 1024,
            "Too much world data arrived during client file checking"
        );
        packets.push_back(packet);
    }
    Ok(())
}

pub(super) fn operands(manifest: &[u8], spells: bool) -> Result<Vec<String>> {
    let mut names: BTreeSet<_> = parse_manifest(manifest)?
        .into_iter()
        .filter(|entry| !entry.is_skipped())
        .map(|entry| entry.name.to_ascii_lowercase())
        .collect();
    if spells {
        names.insert("spells_us.txt".into());
    }
    Ok(names.into_iter().collect())
}

pub(super) fn measure(
    source: &dyn AssetSource,
    manifest: &[u8],
    spells: bool,
    stop: &CancellationToken,
    mut service: impl FnMut() -> Result<()>,
    log: &mut Events<'_>,
) -> Result<(Assets, Vec<String>)> {
    let names = operands(manifest, spells)?;
    let job = source.measure(&names, stop)?;
    let result = (|| {
        let mut next_progress = Instant::now();
        loop {
            ensure!(!stop.is_cancelled(), "shutdown requested");
            if let Some(result) = job.poll() {
                log.send(ClientEvent::FilesChecking(Some(job.progress())))?;
                return result;
            }
            if Instant::now() >= next_progress {
                log.send(ClientEvent::FilesChecking(Some(job.progress())))?;
                next_progress = Instant::now() + Duration::from_millis(250);
            }
            service()?;
        }
    })();
    // Preserve the measurement/transport error if presentation also fails.
    let cleared = log.send(ClientEvent::FilesChecking(None));
    let assets = result?;
    cleared?;
    Ok((assets, names))
}

/// The files a world's validation result names: after its first byte, the
/// manifest numbers of those that don't match, two bytes each. A number the
/// manifest doesn't hold names nothing.
fn named<'a>(manifest: &'a [ManifestEntry], result: &[u8]) -> Vec<&'a ManifestEntry> {
    result
        .get(1..)
        .unwrap_or_default()
        .as_chunks::<2>()
        .0
        .iter()
        .filter_map(|id| manifest.iter().find(|entry| entry.id.to_le_bytes() == *id))
        .collect()
}

fn names(entries: &[&ManifestEntry]) -> Vec<String> {
    entries.iter().map(|entry| entry.name.clone()).collect()
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Acceptance {
    Plain,
    Warning(Vec<String>),
}

/// The world decides whether to let the player in, even for a required file.
/// Only the plain acceptance has been observed. Our policy for other replies
/// is to show warnings even when the world names no file we recognize.
///
/// # Errors
/// A refusal names the files the world blamed. An empty reply also fails.
pub(super) fn accepted(manifest: &[ManifestEntry], result: &[u8]) -> Result<Acceptance> {
    let listed = named(manifest, result);
    match result.first() {
        Some(0) if listed.is_empty() => return Ok(Acceptance::Plain),
        Some(0 | 2..) => return Ok(Acceptance::Warning(names(&listed))),
        Some(1) | None => {}
    }
    let required: Vec<_> = listed
        .iter()
        .copied()
        .filter(|entry| entry.is_required())
        .collect();
    let blamed = if required.is_empty() {
        listed
    } else {
        required
    };
    let result = hex::encode(result);
    if blamed.is_empty() {
        bail!("world client validation returned {result}");
    }
    bail!(
        "world client validation returned {result}: these game files don't match the server's: {}",
        names(&blamed).join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_warning_lets_the_player_in_and_a_refusal_names_its_files() {
        let manifest = parse_manifest(
            b"\x01\x01\x11marked.s3d\0\x02\0\x09required.s3d\0\x03\0\x01plain.s3d\0",
        )
        .unwrap();
        let read = |result: &[u8]| accepted(&manifest, result).map_err(|error| error.to_string());
        assert_eq!(read(&[0]), Ok(Acceptance::Plain));
        assert_eq!(
            read(&[0, 3, 0, 1, 1]),
            Ok(Acceptance::Warning(vec![
                "plain.s3d".into(),
                "marked.s3d".into()
            ]))
        );
        // An unknown number and half a number name nothing.
        assert_eq!(read(&[0, 9, 9, 1]), Ok(Acceptance::Plain));
        assert_eq!(
            read(&[1]),
            Err("world client validation returned 01".into())
        );
        assert_eq!(read(&[]), Err("world client validation returned ".into()));
        assert_eq!(
            read(&[1, 1, 1]),
            Err("world client validation returned 010101: these game files don't match the server's: marked.s3d".into())
        );
        let error = read(&[1, 1, 1, 2, 0]).unwrap_err();
        assert!(error.ends_with("the server's: required.s3d"), "{error}");
        assert_eq!(
            read(&[0, 1, 1, 2, 0]),
            Ok(Acceptance::Warning(vec![
                "marked.s3d".into(),
                "required.s3d".into()
            ]))
        );
    }
    use crate::{assets::AssetJob, client::ClientConfig};
    use std::sync::{mpsc::Sender, Mutex};

    struct Delayed(Mutex<Option<Sender<Result<Assets>>>>);
    impl AssetSource for Delayed {
        fn measure(&self, names: &[String], _stop: &CancellationToken) -> Result<AssetJob> {
            let (job, sent) = AssetJob::controlled(names.len());
            *self.0.lock().unwrap() = Some(sent);
            Ok(job)
        }
    }

    #[test]
    fn a_pending_hash_keeps_servicing_transport_and_clears_progress() {
        let source = Delayed(Mutex::default());
        let config = ClientConfig::new("SYNTHETIC", "SYNTHETIC", "", "");
        let mut events = Vec::new();
        let mut handler = |event| {
            events.push(event);
            Ok(())
        };
        let mut log = Events::new(&config, &mut handler);
        let mut serviced = 0;
        let (_, names) = measure(
            &source,
            b"\x01\x00\x01one.s3d\0\x02\x00\x02skip.eqg\0",
            true,
            &CancellationToken::default(),
            || {
                serviced += 1;
                source.0.lock().unwrap().take().unwrap().send(Ok(Assets {
                    client: "test".into(),
                    files: std::collections::BTreeMap::new(),
                }))?;
                Ok(())
            },
            &mut log,
        )
        .unwrap();
        assert_eq!(serviced, 1);
        assert_eq!(names, ["one.s3d", "spells_us.txt"]);
        assert!(matches!(
            events.first(),
            Some(ClientEvent::FilesChecking(Some(_)))
        ));
        assert!(matches!(
            events.last(),
            Some(ClientEvent::FilesChecking(None))
        ));
    }
}
