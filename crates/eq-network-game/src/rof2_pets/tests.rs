use super::*;
use std::collections::HashSet;

#[test]
fn every_order_has_its_own_server_number() {
    let numbers: HashSet<u32> = PetCommand::ALL.iter().map(|order| wire(*order)).collect();
    assert_eq!(numbers.len(), PetCommand::ALL.len());
    // The server's numbers, which are not Titanium's (back off is 1 there).
    assert_eq!(wire(PetCommand::BackOff), 28);
    assert_eq!(wire(PetCommand::GetLost), 29);
    assert_eq!(wire(PetCommand::Health), 0);
    assert_eq!(wire(PetCommand::Attack), 2);
    assert_eq!(wire(PetCommand::Follow), 4);
    assert_eq!(wire(PetCommand::Sit), 7);
    assert_eq!(wire(PetCommand::Stand), 8);
}

#[test]
fn an_order_is_the_number_then_the_target() {
    let attack = command(PetCommand::Attack, Some(0x0102));
    assert_eq!(attack.opcode, 0x0159);
    assert_eq!(attack.body, [2, 0, 0, 0, 2, 1, 0, 0]);
    let sit = command(PetCommand::Sit, None);
    assert_eq!(sit.body, [7, 0, 0, 0, 0, 0, 0, 0]);
}
