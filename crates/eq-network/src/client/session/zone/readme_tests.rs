//! Holds README.md's table of what each server type offers to what a session
//! with that server type lists.
use super::{servers, Features};
use crate::client::session::chat_link::ChatLink;
use crate::client::ServerProtocol;
use crate::world::Capability;
use eq_network_game::{chat_server::LinkLoss, food::AutoEat};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The table's server type columns, in order.
const COLUMNS: [ServerProtocol; 4] = [
    ServerProtocol::Project1999,
    ServerProtocol::EqEmu,
    ServerProtocol::Quarm,
    ServerProtocol::Takp,
];

/// The features of a session whose world offered a chat server.
fn features(protocol: ServerProtocol, local_only: bool) -> Features {
    let mut setup = servers::Setup::new("Tester", AutoEat::default());
    setup.zone_crash_risk = local_only;
    setup.chat = Some(Arc::new(ChatLink::with(Arc::new(|_, _, _| {
        Err(LinkLoss::Connect)
    }))));
    Features::from_setup(servers::server_type(protocol), &setup)
}

/// What the table says of each capability on one server type.
fn column(protocol: ServerProtocol) -> BTreeMap<String, &'static str> {
    let public = features(protocol, false);
    let (offered, choices) = (public.capabilities(), public.choices());
    let local = features(protocol, true).capabilities();
    Capability::ALL
        .into_iter()
        .map(|capability| {
            let cell = if offered.contains(&capability) {
                "Yes"
            } else if choices.contains(&capability) {
                "Left to the player"
            } else if local.contains(&capability) {
                "Local only"
            } else {
                "–"
            };
            (format!("{capability:?}"), cell)
        })
        .collect()
}

#[test]
fn the_readme_table_says_what_each_server_type_offers() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../README.md");
    let readme = std::fs::read_to_string(path).unwrap();
    let mut rows = BTreeMap::new();
    for line in readme.lines() {
        // A capability's row opens with its name in backticks and has the
        // description and one cell for each server type after it.
        let cells: Vec<_> = line.split('|').map(str::trim).collect();
        let ["", name, _, p99, eqemu, quarm, takp, ""] = cells[..] else {
            continue;
        };
        let Some(name) = name
            .strip_prefix('`')
            .and_then(|name| name.strip_suffix('`'))
        else {
            continue;
        };
        let row = [p99, eqemu, quarm, takp].map(str::to_owned);
        assert!(
            rows.insert(name.to_owned(), row).is_none(),
            "{name} has two rows"
        );
    }
    let columns = COLUMNS.map(column);
    let mut wrong = Vec::new();
    for capability in Capability::ALL {
        let name = format!("{capability:?}");
        let expected = columns.each_ref().map(|column| column[&name]);
        let row = rows.remove(&name);
        if row.as_ref().is_none_or(|row| *row != expected) {
            wrong.push(format!("| `{name}` | ... | {} |", expected.join(" | ")));
        }
    }
    assert!(
        wrong.is_empty(),
        "README.md, \"What each server type offers\", needs these rows:\n{}",
        wrong.join("\n")
    );
    assert!(
        rows.is_empty(),
        "README.md has rows for no capability: {:?}",
        rows.keys()
    );
}
