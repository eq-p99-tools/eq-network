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
fn the_placeholder_answers_nothing() {
    for rule in Server::EqEmuRof2.rules().listed() {
        assert!(matches!(rule.basis, Basis::Unused(_)), "{}", rule.name);
    }
}

#[test]
fn a_shared_login_server_shows_only_the_servers_own_worlds() {
    let worlds = Server::Project1999.rules().worlds.value;
    assert!(worlds.shows("Project 1999 Blue"));
    assert!(!worlds.shows("Another world"));
    assert!(Server::EqEmu.rules().worlds.value.shows("Another world"));
}
