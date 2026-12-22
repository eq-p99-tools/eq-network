//! The table of every server's rules in `docs/api/server-rules.md`, printed
//! from what each server type and its features do. A move of a rule must
//! leave the table as it is.

use super::*;
use std::{collections::BTreeMap, fmt::Write as _, path::Path};

/// The servers a player can log in to, as the table names them. `EqEmuRof2`
/// offers nothing yet, so it keeps no rules.
const SERVERS: [(ServerProtocol, &str); 4] = [
    (ServerProtocol::Project1999, "P99"),
    (ServerProtocol::EqEmu, "EQEmu"),
    (ServerProtocol::Takp, "TAKP"),
    (ServerProtocol::Quarm, "Quarm"),
];

/// Every rule, in the table's order, with the question it answers.
const RULES: &[(&str, &str)] = &[
    (
        "worlds",
        "Which worlds of the login server's list the player is shown",
    ),
    ("creation", "Which characters can be created"),
    ("deletion", "How a character is deleted"),
    (
        "start_choice",
        "Whether the start zone is chosen right after creation",
    ),
    (
        "character_preview",
        "Whether the character list carries each character's look",
    ),
    (
        "saved_heading_turn",
        "A full turn in a saved profile's headings",
    ),
    (
        "system_info",
        "Whether the client reports the player's machine",
    ),
    ("list_polls", "Whether a list notice may be answered"),
    ("spell_tables", "Where spell definitions come from"),
    (
        "gameplay_departures",
        "Whether options the original client lacks are offered",
    ),
    (
        "event_saves",
        "Whether the client asks for a save after certain events",
    ),
    ("peer_close", "What a close without a reason means"),
    (
        "same_zone_line",
        "Whether a zone line inside the zone moves the player locally",
    ),
    (
        "same_zone_bind_reply",
        "The zone number that stands for this zone when a bind move is approved",
    ),
    (
        "bind_offer_means_death",
        "Whether an unasked move to the bind point says the player died",
    ),
    (
        "spell_landing_flag",
        "The effect flag that says a spell landed",
    ),
    (
        "considers_by_level",
        "Whether an NPC's consider color is worked out from its level",
    ),
    (
        "chat_link_growth",
        "How much the server grows an item link in chat",
    ),
    (
        "eqmac_item_records",
        "What says an item in the Mac client\'s packets stacks",
    ),
    (
        "inventory_moves",
        "Where items may go, and what silence after a move means",
    ),
    ("coin_split", "Whether a split of coins is answered"),
    ("loot_empty_cursor", "Whether looting needs an empty cursor"),
    (
        "loot_item_pace",
        "The least time between two item requests on a corpse",
    ),
    ("station_items", "Which items may go into a world container"),
    ("combine_clear", "When a combine clears its container"),
    (
        "ranged_rank",
        "What a ranged attack needs to know of the skill",
    ),
    (
        "bandage_stock",
        "Whether the inventory waits for the bandage to leave it",
    ),
    (
        "knight_reuse",
        "How long Lay on Hands and Harm Touch take to come back",
    ),
    (
        "luclin_port_begins",
        "Whether the server renames the start of some Luclin port spells",
    ),
    ("buff_cancel", "What cancels a buff"),
    ("skill_training", "When a practice is paid for"),
    (
        "own_death_report",
        "The hit points at which the client reports its own death",
    ),
    ("corpse_consent", "What a second consent does"),
    ("corpse_drop", "Whether a dragged corpse can be dropped"),
    (
        "corpse_summon_pace",
        "The least time between two corpse summons",
    ),
    (
        "resurrection_question",
        "Which resurrection offers are shown",
    ),
    (
        "resurrection_yes",
        "Who moves the player after a yes to a resurrection",
    ),
    ("resurrection_wait", "How long a resurrection offer waits"),
    ("translocate_question", "Which translocate offers are shown"),
    (
        "translocate_yes",
        "Who moves the player after a yes to a translocate",
    ),
    ("translocate_wait", "How long a translocate offer waits"),
    ("sacrifice_wait", "How long a sacrifice offer waits"),
    ("assist_answer", "How the answer to an assist is taken"),
    ("roll_ends", "Which ends a roll may have"),
    ("emote_text", "How an emote's text is sent"),
    (
        "surname_limits",
        "What the client checks of a surname before asking",
    ),
    ("anonymity_change", "When a change of anonymity counts"),
    ("group_requests", "How group requests are sent"),
    ("pet_orders", "Which pet orders are taken"),
];

fn rules(protocol: ServerProtocol) -> BTreeMap<&'static str, String> {
    let server = server_type(protocol);
    let mut rules: BTreeMap<_, _> = server
        .rules()
        .listed()
        .into_iter()
        .map(|rule| (rule.name, rule.value))
        .collect();
    let player = eq_network_game::food::AutoEat::default();
    for provided in server.features(&Setup::new("Tester", player)) {
        for (name, value) in provided.feature.kept_rules() {
            // A feature built with a rule holds its own server's.
            match rules.get(name) {
                Some(listed) => assert_eq!(*listed, value, "{protocol:?} {name}"),
                None => _ = rules.insert(name, value),
            }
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
    for (rule, question) in RULES {
        assert!(
            servers.iter().any(|rules| rules.contains_key(rule)),
            "{rule}"
        );
        let _ = write!(table, "| `{rule}` | {question} |");
        for rules in &servers {
            // A server without the feature keeps no rule for it.
            let value = rules.get(rule).map_or("None", String::as_str);
            let _ = write!(table, " {} |", cell(value));
        }
        table.push('\n');
    }
    for rules in &servers {
        for kept in rules.keys() {
            assert!(
                RULES.iter().any(|(rule, _)| rule == kept),
                "{kept} is not listed"
            );
        }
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
