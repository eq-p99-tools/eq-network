//! Holds API-CONTRACT.md's table of which commands grow stale to the match in
//! [`GameCommand::created`](super::GameCommand::created).
use std::collections::BTreeMap;

const EVERY: &str = "Every command";
const NAMED: &str = "Those the group's `expires` names";
const NONE: &str = "No command";

/// The commands the table leaves to the text below it: the two that carry no
/// stamp but are written like a group, and the group with a rule of its own.
const OUTSIDE: [&str; 3] = ["DeleteCharacter", "SendChat", "Hazard"];

/// A file of the repository, by its path from the workspace.
fn read(path: &str) -> String {
    std::fs::read_to_string(format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// Each command group and the table row it belongs in, from the source of the
/// match. The compiler makes that match name every group.
fn from_the_code(source: &str) -> BTreeMap<String, &'static str> {
    let body: String = source
        .lines()
        .skip_while(|line| !line.contains("pub const fn created("))
        .skip(1)
        .take_while(|line| *line != "    }")
        .flat_map(|line| [line.trim(), " "])
        .collect();
    let pieces: Vec<&str> = body.split("=>").collect();
    let mut rows = BTreeMap::new();
    // What follows an arrow is the arm's answer and then the next arm's
    // pattern, and no answer names a command.
    for arm in pieces.windows(2) {
        for name in arm[0].split("Self::").skip(1) {
            let end = name.find(|c: char| !c.is_alphanumeric()).unwrap();
            let (name, rest) = name.split_at(end);
            if !rest.starts_with('(') || OUTSIDE.contains(&name) {
                continue;
            }
            let answer = arm[1].trim_start();
            let row = if answer.starts_with("Some(stamped.stamp.created),") {
                EVERY
            } else if answer.starts_with("stale(stamped.command.expires(), stamped.stamp),") {
                NAMED
            } else if answer.starts_with("None,") {
                NONE
            } else {
                panic!("{name} has a rule this test does not know: {answer}");
            };
            assert!(rows.insert(name.to_owned(), row).is_none(), "{name} twice");
        }
    }
    rows
}

/// Each command group and the row that names it, from the table.
fn from_the_contract(contract: &str) -> BTreeMap<String, &'static str> {
    let mut rows = BTreeMap::new();
    for line in contract.lines() {
        let cells: Vec<_> = line.split('|').map(str::trim).collect();
        let ["", rule, groups, ""] = cells[..] else {
            continue;
        };
        let Some(row) = [EVERY, NAMED, NONE].into_iter().find(|row| *row == rule) else {
            continue;
        };
        for group in groups.split(", ") {
            let group = group.trim_matches('`').to_owned();
            assert!(!rows.contains_key(&group), "the table names {group} twice");
            rows.insert(group, row);
        }
    }
    rows
}

#[test]
fn the_contract_says_which_commands_grow_stale() {
    let code = from_the_code(&read("crates/eq-network-game/src/command.rs"));
    let table = from_the_contract(&read("API-CONTRACT.md"));
    for row in [EVERY, NAMED, NONE] {
        assert!(code.values().any(|found| *found == row), "no group: {row}");
    }
    let mut wrong = Vec::new();
    for (group, row) in &code {
        match table.get(group) {
            Some(found) if found == row => {}
            Some(found) => wrong.push(format!("{group}: move it from \"{found}\" to \"{row}\"")),
            None => wrong.push(format!("{group}: add it to \"{row}\"")),
        }
    }
    for group in table.keys().filter(|group| !code.contains_key(*group)) {
        wrong.push(format!("{group}: remove it, no such group"));
    }
    assert!(
        wrong.is_empty(),
        "API-CONTRACT.md's table of what grows stale is wrong:\n{}",
        wrong.join("\n")
    );
}
