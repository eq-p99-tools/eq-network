use super::*;

#[test]
fn only_a_repeat_of_an_unresolved_check_sends_the_fixed_action() {
    let mut config = config();
    config.protocol = ServerProtocol::Project1999;
    let identity = ClientIdentity::new("example-host", "example-user");
    let credentials = credentials();
    for (count, actions) in [(1, 0), (2, 1), (3, 1), (4, 2)] {
        let mut script = Script::titanium(1.0);
        for _ in 0..count {
            script.packet(0x1253, vec![2]);
        }
        let mut handler = |_| Ok(());
        let stop = CancellationToken::default();
        let context = super::context(&config, &identity, &credentials, &stop, None);
        script.stop_when_drained = Some(stop.clone());
        let exit = run_script(
            &context,
            &mut script,
            &mut Events::new(&config, &mut handler),
        )
        .unwrap();
        assert!(matches!(exit, ZoneExit::Stopped));
        assert_eq!(
            script.sent.iter().filter(|&&op| op == 0x1253).count(),
            actions,
            "after {count} checks"
        );
    }
}
