//! The table of every server's rules in `docs/api/server-rules.md`, printed
//! from [`eq_network_game::server_rules`], with every feature held to it.

use super::*;
use eq_network_game::server_rules::Listed;
use std::{fmt::Write as _, path::Path};

/// The servers a player can log in to, as the table names them. `EqEmuRof2`
/// offers nothing yet, so its rules say nothing.
const SERVERS: [(ServerProtocol, &str); 4] = [
    (ServerProtocol::Project1999, "P99"),
    (ServerProtocol::EqEmu, "EQEmu"),
    (ServerProtocol::Takp, "TAKP"),
    (ServerProtocol::Quarm, "Quarm"),
];

/// The rules of a server, which its features are held to as well: each was
/// built with its own server's, and with none that isn't listed.
fn rules(protocol: ServerProtocol) -> Vec<Listed> {
    let server = server_type(protocol);
    let rules = server.rules().listed();
    let player = eq_network_game::food::AutoEat::default();
    for provided in server.features(&Setup::new("Tester", player)) {
        for (name, value) in provided.feature.kept_rules() {
            let listed = rules.iter().find(|rule| rule.name == name);
            assert_eq!(
                listed.map(|rule| &rule.value),
                Some(&value),
                "{protocol:?} {name}"
            );
        }
    }
    rules
}

/// A value as the table writes it: without the wrapping of an optional one,
/// whose absence reads "none".
fn cell(value: &str) -> String {
    let value = value
        .strip_prefix("Some(")
        .and_then(|value| value.strip_suffix(')'))
        .unwrap_or(value);
    match value {
        "true" => "yes".into(),
        "false" => "no".into(),
        "None" => "none".into(),
        value => format!("`{value}`"),
    }
}

fn table() -> String {
    let servers = SERVERS.map(|(protocol, _)| rules(protocol));
    let mut table = "| Rule | Question |".to_owned();
    for (_, name) in SERVERS {
        let _ = write!(table, " {name} |");
    }
    table.push_str("\n| --- | --- | --- | --- | --- | --- |\n");
    for (at, rule) in servers[0].iter().enumerate() {
        let _ = write!(table, "| `{}` | {} |", rule.name, rule.question);
        for rules in &servers {
            let _ = write!(table, " {} |", cell(&rules[at].value));
        }
        table.push('\n');
    }
    table
}

/// What each server's rules rest on, a table for each server.
fn evidence() -> String {
    let mut page = String::new();
    for (protocol, name) in SERVERS {
        let _ = write!(
            page,
            "\n### {name}\n\n| Rule | Rests on | Evidence |\n| --- | --- | --- |\n"
        );
        for rule in protocol.rules().listed() {
            let _ = writeln!(
                page,
                "| `{}` | {} | {} |",
                rule.name,
                rule.basis.kind(),
                rule.basis.evidence()
            );
        }
    }
    page.push('\n');
    page
}

/// Compares the part of the page between two marks with what the code says,
/// or writes it there when asked to.
fn hold(mark: &str, printed: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/api/server-rules.md");
    let page = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\r\n", "\n");
    let (start, end) = (
        format!("<!-- {mark} -->\n"),
        format!("<!-- end of {mark} -->"),
    );
    let (before, rest) = page.split_once(&start).unwrap();
    let (written, after) = rest.split_once(&end).unwrap();
    if std::env::var_os("EQ_WRITE_DOCS").is_some() {
        std::fs::write(&path, format!("{before}{start}{printed}{end}{after}")).unwrap();
        return;
    }
    assert_eq!(
        written, printed,
        "run this test once with EQ_WRITE_DOCS=1 if the change is meant"
    );
}

#[test]
fn the_printed_rules_are_the_servers_own() {
    hold("rules", &table());
    hold("evidence", &evidence());
}
