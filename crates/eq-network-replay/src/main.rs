//! `eq-clip`: finds the sessions in a packet capture and cuts short,
//! labeled, scrubbed clips from them. See the crate's README.

use anyhow::{bail, ensure, Context, Result};
use eq_network_game::GameDialect;
use eq_network_replay::capture::{self, Direction, Stage};
use eq_network_replay::clip::{generation_from_word, Clip, ClipPacket};
use eq_network_replay::{decode, scrub};
use std::path::PathBuf;

const USAGE: &str = "\
eq-clip list <capture>
    The SOE sessions in a pcap or pcapng file, numbered.
eq-clip packets <capture> <session> [--generation titanium]
    One line per application packet of a session, with what it reads as.
eq-clip cut <capture> <session> --generation titanium --from <n> --to <n>
        --label <area/what> --about <text> --source <text> [--name <name>]...
        [--server-only] [--stage zone|world] [--out <file.clip>]
    Cuts packets n..=n into a scrubbed clip (default under clips/), writes
    what the decoders read from it beside it, and prints what the scrub did.
    Refuses a generation whose player names the scrub can't find yet (all but
    titanium), a cut with a name-carrying packet that doesn't read, and one
    with a client packet the scrub doesn't know (--server-only leaves the
    client's packets out).
eq-clip rescrub <file.clip>...
    Applies the scrub's rules that need no names (addresses, item serials,
    checksums) to kept clips again, and rewrites their .expected.
eq-clip show <file.clip>
    What the decoders read from a clip.
eq-clip seeds <out-folder>
    Writes every kept clip's server packets as fuzz seeds (opcode then body).";

/// The world packet that carries the account's login key: never kept.
const LOGIN_KEY_OPCODE: u16 = 0x4dd0;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first() else {
        println!("{USAGE}");
        return Ok(());
    };
    let options = Options::parse(args.get(1..).unwrap_or_default())?;
    match command.as_str() {
        "list" => list(&options),
        "packets" => packets(&options),
        "cut" => cut(&options),
        "show" => {
            let path = options.positional(0)?;
            let clip = Clip::parse(&std::fs::read_to_string(path)?)?;
            print!("{}", decode::replay(&clip));
            Ok(())
        }
        "seeds" => seeds(&options),
        "rescrub" => rescrub(&options),
        _ => {
            println!("{USAGE}");
            bail!("unknown command `{command}`")
        }
    }
}

#[derive(Default)]
struct Options {
    positional: Vec<String>,
    named: Vec<(String, String)>,
    flags: Vec<String>,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if let Some(name) = arg.strip_prefix("--") {
                if name == "server-only" {
                    options.flags.push(name.to_owned());
                } else {
                    let value = args
                        .next()
                        .with_context(|| format!("--{name} needs a value"))?;
                    options.named.push((name.to_owned(), value.clone()));
                }
            } else {
                options.positional.push(arg.clone());
            }
        }
        Ok(options)
    }

    fn positional(&self, index: usize) -> Result<&str> {
        self.positional
            .get(index)
            .map(String::as_str)
            .with_context(|| format!("missing argument {}\n{USAGE}", index + 1))
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.named
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn all(&self, name: &str) -> Vec<String> {
        self.named
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
            .collect()
    }

    fn required(&self, name: &str) -> Result<&str> {
        self.get(name)
            .with_context(|| format!("--{name} is required\n{USAGE}"))
    }

    fn generation(&self) -> Result<GameDialect> {
        let word = self.get("generation").unwrap_or("titanium");
        generation_from_word(word).with_context(|| format!("unknown generation `{word}`"))
    }

    fn session(&self) -> Result<capture::Conversation> {
        let sessions = capture::read(&PathBuf::from(self.positional(0)?))?;
        let number: usize = self.positional(1)?.parse().context("session is a number")?;
        let session = sessions
            .into_iter()
            .nth(number)
            .with_context(|| format!("no session {number}; see `eq-clip list`"))?;
        if let Some(missing) = session.missing() {
            eprintln!("warning: session {number} is not whole: {missing}");
        }
        Ok(session)
    }
}

/// Hours, minutes, seconds and milliseconds of a capture time, UTC.
fn clock(micros: u64) -> String {
    let millis = micros / 1000;
    let seconds = millis / 1000;
    format!(
        "{:02}:{:02}:{:02}.{:03}Z",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60,
        millis % 1000
    )
}

fn list(options: &Options) -> Result<()> {
    let sessions = capture::read(&PathBuf::from(options.positional(0)?))?;
    for (number, session) in sessions.iter().enumerate() {
        let last = session.packets.last().map_or(session.started, |p| p.micros);
        println!(
            "{number}: {} client port {} -> server port {}, {} packets, {} to {}{}{}",
            session.stage().word(),
            session.client.port(),
            session.server.port(),
            session.packets.len(),
            clock(session.started),
            clock(last),
            session
                .ended
                .as_deref()
                .map(|e| format!(" (ended: {e})"))
                .unwrap_or_default(),
            session
                .missing()
                .map(|m| format!(" (missing: {m})"))
                .unwrap_or_default(),
        );
    }
    Ok(())
}

fn packets(options: &Options) -> Result<()> {
    let session = options.session()?;
    let generation = options.generation()?;
    let stage = session.stage();
    for (index, packet) in session.packets.iter().enumerate() {
        let read = if packet.direction == Direction::Server {
            decode::server_packet(generation, stage, packet.opcode, &packet.body)
        } else {
            Vec::new()
        };
        let mut summary = read.first().cloned().unwrap_or_default();
        if summary.len() > 110 {
            let cut = (0..=110)
                .rev()
                .find(|&i| summary.is_char_boundary(i))
                .unwrap_or(0);
            summary.truncate(cut);
            summary.push_str("...");
        }
        println!(
            "{index:6} {} {} {:#06x} {:6}  {summary}",
            clock(packet.micros),
            packet.direction.letter(),
            packet.opcode,
            packet.body.len()
        );
    }
    Ok(())
}

fn cut(options: &Options) -> Result<()> {
    let session = options.session()?;
    let stage = match options.get("stage") {
        Some(word) => Stage::from_word(word).with_context(|| format!("unknown stage `{word}`"))?,
        None => session.stage(),
    };
    ensure!(
        stage != Stage::Login,
        "login sessions carry account names and credentials and are never cut"
    );
    // No default here: read as another generation's, names would stay in.
    options.required("generation")?;
    let from: usize = options.required("from")?.parse()?;
    let to: usize = options.required("to")?.parse()?;
    ensure!(
        from <= to && to < session.packets.len(),
        "packets {from}..={to} are not in the session"
    );
    let server_only = options.flags.iter().any(|f| f == "server-only");
    let chosen: Vec<_> = session
        .packets
        .get(from..=to)
        .unwrap_or_default()
        .iter()
        .filter(|p| !(server_only && p.direction == Direction::Client))
        .filter(|p| !(p.direction == Direction::Client && p.opcode == LOGIN_KEY_OPCODE))
        .collect();
    let start = chosen.first().map_or(0, |p| p.micros);
    let label = options.required("label")?.to_owned();
    ensure!(
        label.split('/').all(|part| !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')),
        "a label is lowercase words joined by - in /-separated parts, such as zoning/felwithe-out"
    );
    let mut clip = Clip {
        label: label.clone(),
        about: options.required("about")?.to_owned(),
        generation: options.generation()?,
        stage,
        source: options.required("source")?.to_owned(),
        packets: chosen
            .iter()
            .map(|p| ClipPacket {
                millis: (p.micros - start) / 1000,
                direction: p.direction,
                opcode: p.opcode,
                body: p.body.clone(),
            })
            .collect(),
    };
    let report = scrub::scrub(&mut clip, &options.all("name"))?;
    let out = options.get("out").map_or_else(
        || {
            eq_network_replay::clips_folder()
                .join(eq_network_replay::clip::generation_word(clip.generation))
                .join(format!("{label}.clip"))
        },
        PathBuf::from,
    );
    if let Some(folder) = out.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(&out, clip.to_text())?;
    std::fs::write(out.with_extension("expected"), decode::replay(&clip))?;
    println!("Wrote {} ({} packets).", out.display(), clip.packets.len());
    println!("Names replaced:");
    for (name, fake) in &report.names {
        println!("  {name} -> {fake}");
    }
    println!(
        "{} player chat texts and {} addresses replaced, {} item serials and {} checksums zeroed.",
        report.texts, report.addresses, report.serials, report.checksums
    );
    println!("Check these words left in the bodies before keeping the clip:");
    for word in &report.words {
        println!("  {word}");
    }
    Ok(())
}

fn rescrub(options: &Options) -> Result<()> {
    ensure!(
        !options.positional.is_empty(),
        "name the clips to rescrub\n{USAGE}"
    );
    for path in &options.positional {
        let path = PathBuf::from(path);
        let mut clip = Clip::parse(&std::fs::read_to_string(&path)?)?;
        let mut report = scrub::Report::default();
        scrub::scrub_fields(&mut clip, &mut report);
        std::fs::write(&path, clip.to_text())?;
        std::fs::write(path.with_extension("expected"), decode::replay(&clip))?;
        println!(
            "{}: {} addresses, {} item serials, {} checksums.",
            path.display(),
            report.addresses,
            report.serials,
            report.checksums
        );
    }
    Ok(())
}

fn seeds(options: &Options) -> Result<()> {
    let out = PathBuf::from(options.positional(0)?);
    std::fs::create_dir_all(&out)?;
    let mut written = 0;
    for path in eq_network_replay::clip_files(&eq_network_replay::clips_folder())? {
        let clip = Clip::parse(&std::fs::read_to_string(&path)?)?;
        for packet in clip
            .packets
            .iter()
            .filter(|p| p.direction == Direction::Server)
        {
            let mut seed = packet.opcode.to_le_bytes().to_vec();
            seed.extend_from_slice(&packet.body);
            let name = format!("{:04x}-{:016x}", packet.opcode, fingerprint(&seed));
            std::fs::write(out.join(name), seed)?;
            written += 1;
        }
    }
    println!("Wrote {written} seeds to {}.", out.display());
    Ok(())
}

/// A stable name for a seed's bytes (FNV-1a).
fn fingerprint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &b| {
        (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}
