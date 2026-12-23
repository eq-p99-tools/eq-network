//! Short, labeled clips cut from packet captures, and their replay through
//! eq-network's decoders.
//!
//! A capture of a whole play session is large and full of names. A clip is
//! the few packets that show one thing (a zone change, a bandage, a loot),
//! read through the same transport session the client runs live, with
//! every player's name and words scrubbed out. Each clip keeps beside it
//! what the decoders read from it; the replay test reads every clip again
//! and fails when that changes. See the crate's README.

pub mod capture;
pub mod clip;
pub mod decode;
pub mod pcap;
pub mod scrub;

use std::path::{Path, PathBuf};

/// The folder the kept clips live in: this crate's, where cargo runs it now.
///
/// A build cache or a target folder shared by several checkouts can hand
/// over a binary built in another one, whose folder may be gone, so the
/// path from the build counts only without cargo.
#[must_use]
pub fn clips_folder() -> PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR")
        .map_or_else(|| env!("CARGO_MANIFEST_DIR").into(), PathBuf::from)
        .join("clips")
}

/// Every clip file under `folder`, sorted.
///
/// # Errors
/// Returns an error when a folder cannot be read.
pub fn clip_files(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder)? {
            let path = entry?.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "clip") {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}
