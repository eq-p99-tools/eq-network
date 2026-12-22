//! Holds what the features say they take ([`Feature::hears`]) to what their
//! sources read, both ways: a message read but not said would be recorded as
//! dropped, and one said but not read would be dropped with no record.
//!
//! [`Feature::hears`]: super::super::feature::Feature::hears
use std::collections::BTreeSet;
use std::path::Path;

/// What the session makes itself, which no packet needs accounted for.
const OWN_NEWS: [&str; 2] = ["Message::HitInterrupt", "WorldEvent::Carriers"];

/// What the reading of a packet accounts for, whichever feature reads it.
const COUNTED: [&str; 1] = ["Message::Unreadable"];

/// One implementation of the interface.
struct Taken {
    /// The feature's type.
    name: String,
    /// What it says it takes.
    said: BTreeSet<String>,
    /// What its steps read that the host does not hear.
    read: BTreeSet<String>,
    /// Everything its module names outside what it says.
    named: BTreeSet<String>,
}

/// The messages and events `source` names, comments aside.
fn names(source: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for line in source.lines() {
        if line.trim_start().starts_with("//") {
            continue;
        }
        for kind in ["Message::", "WorldEvent::"] {
            for (at, _) in line.match_indices(kind) {
                // `purchases::Message::` and the like are other types.
                if line[..at].ends_with(|before: char| before.is_alphanumeric() || before == ':') {
                    continue;
                }
                let variant: String = line[at + kind.len()..]
                    .chars()
                    .take_while(|letter| letter.is_alphanumeric())
                    .collect();
                // An event is named by its own type.
                if variant.starts_with(char::is_uppercase) && variant != "Event" {
                    names.insert(format!("{kind}{variant}"));
                }
            }
        }
    }
    names
}

/// The step `name` of an implementation, up to its closing brace; empty
/// where it keeps the default.
fn step<'a>(implementation: &'a str, name: &str) -> &'a str {
    let Some(start) = implementation.find(&format!("\n    fn {name}(")) else {
        return "";
    };
    let step = &implementation[start..];
    // The last step's brace ends the implementation.
    &step[..step.find("\n    }\n").unwrap_or(step.len())]
}

/// A source without its own tests.
fn source(path: &Path) -> String {
    let source = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    let tests = source.find("\nmod tests {").unwrap_or(source.len());
    source[..tests].to_owned()
}

/// The sources under a module's folder, without its tests.
fn below(folder: &Path) -> String {
    let mut sources = String::new();
    let Ok(entries) = folder.read_dir() else {
        return sources;
    };
    for path in entries.map(|entry| entry.unwrap().path()) {
        let name = path.file_stem().unwrap().to_string_lossy();
        if name.ends_with("tests") {
            continue;
        }
        if path.is_dir() {
            sources += &below(&path);
        } else {
            sources += &source(&path);
        }
    }
    sources
}

/// Every feature, from the session's modules.
fn features() -> Vec<Taken> {
    let session = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/client/session");
    let mut features = Vec::new();
    for path in session
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().path())
    {
        if path.is_dir() || path.to_string_lossy().ends_with("tests.rs") {
            continue;
        }
        let module = source(&path);
        let helpers = below(&path.with_extension(""));
        for (at, header) in module.match_indices("\nimpl Feature for ") {
            let implementation = &module[at..];
            let implementation = &implementation[..implementation.find("\n}\n").expect("it ends")];
            let name = implementation[header.len()..]
                .chars()
                .take_while(|letter| letter.is_alphanumeric())
                .collect();
            let hears = step(implementation, "hears");
            // Before the admission the host hears nothing, so what a feature
            // stages counts; after it, only what is no event does.
            let mut read = names(step(implementation, "admit"));
            read.extend(names(step(implementation, "admit_received")));
            for observed in ["observe", "observe_received"] {
                read.extend(
                    names(step(implementation, observed))
                        .into_iter()
                        .filter(|name| name.starts_with("Message::")),
                );
            }
            features.push(Taken {
                name,
                said: names(hears),
                read,
                named: names(&(module.replace(hears, "") + &helpers)),
            });
        }
    }
    assert!(features.len() > 40, "only {} features", features.len());
    features
}

#[test]
fn whatever_a_feature_reads_for_itself_some_feature_says_it_takes() {
    let features = features();
    let said: BTreeSet<_> = features.iter().flat_map(|one| &one.said).collect();
    for feature in &features {
        let unsaid: Vec<_> = feature
            .read
            .iter()
            .filter(|name| !said.contains(name))
            .filter(|name| !OWN_NEWS.contains(&name.as_str()) && !COUNTED.contains(&name.as_str()))
            .collect();
        assert!(
            unsaid.is_empty(),
            "{} reads {unsaid:?}, which no feature's `hears` names, so each is recorded as dropped",
            feature.name
        );
    }
}

#[test]
fn whatever_a_feature_says_it_takes_its_module_reads() {
    for feature in features() {
        let unread: Vec<_> = feature.said.difference(&feature.named).collect();
        assert!(
            unread.is_empty(),
            "{} says it takes {unread:?}, which nothing in its module reads, so each would be \
             dropped with no record",
            feature.name
        );
    }
}
