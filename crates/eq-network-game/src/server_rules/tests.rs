use super::*;

#[test]
fn every_server_answers_every_rule_with_evidence() {
    for server in Server::ALL {
        let rules = server.rules();
        assert_eq!(rules.server, server);
        for rule in rules.listed() {
            let evidence = rule.basis.evidence();
            assert!(evidence.len() > 3, "{server:?} {}", rule.name);
            assert!(!evidence.ends_with('.'), "{server:?} {}", rule.name);
        }
    }
}

/// `..` would hand a server another's answer, its evidence included, with
/// nothing to say so: a borrowed answer is written `assumed(EQEMU.x.value, …)`.
#[test]
fn no_server_takes_the_rest_of_its_rules_from_another() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/src/server_rules");
    let mut read = 0;
    for file in std::fs::read_dir(folder).unwrap() {
        let path = file.unwrap().path();
        if path.ends_with("tests.rs") {
            continue;
        }
        read += 1;
        for (at, line) in std::fs::read_to_string(&path).unwrap().lines().enumerate() {
            let code = line.split("//").next().unwrap_or_default();
            assert!(!code.contains(".."), "{}:{}", path.display(), at + 1);
        }
    }
    assert_eq!(read, Server::ALL.len());
}

#[test]
fn a_rule_p99_only_borrows_is_marked_so() {
    // Its server's source is not public, so nothing there can rest on it.
    for rule in Server::Project1999.rules().listed() {
        assert!(
            !matches!(rule.basis, Basis::ServerSource(_)),
            "{}",
            rule.name
        );
    }
}

#[test]
fn the_placeholder_answers_only_what_a_built_feature_asks() {
    // Each rule a built `RoF2` feature reads is answered here, and no
    // other: the rest stay unused until their feature is built.
    const ANSWERED: [&str; 5] = [
        "inventory_moves",
        "loot_empty_cursor",
        "loot_item_pace",
        "group_requests",
        "pet_orders",
    ];
    for rule in Server::EqEmuRof2.rules().listed() {
        assert_eq!(
            matches!(rule.basis, Basis::Unused(_)),
            !ANSWERED.contains(&rule.name),
            "{}",
            rule.name
        );
    }
}

#[test]
fn a_shared_login_server_shows_only_the_servers_own_worlds() {
    assert!(Server::Project1999.shows("Project 1999 Blue"));
    assert!(!Server::Project1999.shows("Another world"));
    for other in [Server::EqEmu, Server::Takp, Server::Quarm] {
        assert!(other.shows("Another world"));
        // Its rules would be the wrong ones there.
        assert!(!other.shows("Project 1999 Blue"));
    }
    assert_eq!(
        Server::owning("Project 1999 Blue"),
        Some(Server::Project1999)
    );
    assert_eq!(Server::owning("Another world"), None);
}
