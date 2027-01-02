use super::*;

#[test]
fn copper_is_added_platinum_first() {
    assert_eq!(
        Coins::from_copper(12_345),
        Coins {
            platinum: 12,
            gold: 3,
            silver: 4,
            copper: 5
        }
    );
    assert!(Coins::from_copper(0).is_empty());
}

#[test]
fn eqmacs_profile_says_what_is_carried_on_the_cursor_and_in_the_bank() {
    let mut profile = vec![0; crate::quarm::PROFILE_SIZE];
    let mut put = |start: usize, counts: [i32; 4]| {
        for (index, count) in counts.into_iter().enumerate() {
            let at = start + index * 4;
            profile[at..at + 4].copy_from_slice(&count.to_le_bytes());
        }
    };
    put(2924, [1, 2, 3, 4]);
    put(2940, [50, 0, 0, 9]);
    put(2956, [0, 7, 0, 0]);
    let coins = |platinum, gold, silver, copper| Coins {
        platinum,
        gold,
        silver,
        copper,
    };
    assert_eq!(eqmac_coins(&profile).unwrap(), coins(1, 2, 3, 4));
    assert_eq!(
        eqmac_elsewhere(&profile).unwrap(),
        (coins(0, 7, 0, 0), coins(50, 0, 0, 9))
    );
    profile[2936..2940].copy_from_slice(&(-1i32).to_le_bytes());
    assert!(eqmac_coins(&profile).is_err());
    assert!(eqmac_elsewhere(&profile[1..]).is_err());
}

#[test]
fn takp_says_what_it_added_to_the_purse_one_kind_at_a_time() {
    let notice = |trader: u16, kind: u16, amount: i32| {
        let mut body = [0; 8];
        body[..2].copy_from_slice(&trader.to_le_bytes());
        body[2..4].copy_from_slice(&kind.to_le_bytes());
        body[4..].copy_from_slice(&amount.to_le_bytes());
        body
    };
    let added = |coin: Coin, amount| {
        let mut coins = Coins::default();
        *coins.of_mut(coin) = amount;
        coins
    };
    for (kind, coin) in [
        (3, Coin::Platinum),
        (2, Coin::Gold),
        (1, Coin::Silver),
        (0, Coin::Copper),
    ] {
        assert_eq!(
            eqmac_purse_addition(&notice(0, kind, 12)).unwrap(),
            added(coin, 12)
        );
    }
    // Another trader, an unknown kind, a negative amount, another length.
    assert!(eqmac_purse_addition(&notice(7, 3, 12)).is_err());
    assert!(eqmac_purse_addition(&notice(0, 4, 12)).is_err());
    assert!(eqmac_purse_addition(&notice(0, 3, -1)).is_err());
    assert!(eqmac_purse_addition(&notice(0, 3, 12)[..7]).is_err());
}

#[test]
fn a_destroy_moves_one_kind_from_the_cursor_to_the_servers_slot_minus_one() {
    let destroy = CoinDestroy {
        coin: Coin::Platinum,
        amount: 25,
    };
    let titanium = destroy.encode().unwrap();
    assert_eq!(titanium.opcode, MOVE_OPCODE);
    let mut expected = Vec::new();
    for word in [0i32, -1, 3, 3, 25] {
        expected.extend_from_slice(&word.to_le_bytes());
    }
    assert_eq!(titanium.body, expected);
    assert_eq!(&titanium.body[4..8], &[0xff; 4]);
    let eqmac = destroy.encode_eqmac().unwrap();
    assert_eq!(eqmac.opcode, EQMAC_MOVE_OPCODE);
    assert_eq!(eqmac.body, expected);
    // Nothing destroyed, or more than the signed count carries.
    for amount in [0, u32::MAX] {
        let refused = CoinDestroy { amount, ..destroy };
        assert!(refused.encode().is_err());
        assert!(refused.encode_eqmac().is_err());
    }
}

#[test]
fn a_wallet_destroys_from_the_cursor_only() {
    let coins = |platinum, gold| Coins {
        platinum,
        gold,
        silver: 0,
        copper: 0,
    };
    let mut wallet = Wallet {
        purse: Some(coins(9, 9)),
        cursor: coins(4, 2),
        bank: Some(coins(1, 1)),
        given: coins(0, 0),
        offered: coins(0, 0),
    };
    let gold = |amount| CoinDestroy {
        coin: Coin::Gold,
        amount,
    };
    let before = wallet;
    assert!(wallet.destroy(gold(0)).is_err());
    assert!(wallet.destroy(gold(3)).is_err());
    assert!(wallet
        .destroy(CoinDestroy {
            coin: Coin::Silver,
            amount: 1
        })
        .is_err());
    assert_eq!(wallet, before);
    wallet.destroy(gold(2)).unwrap();
    assert_eq!(wallet.cursor, coins(4, 0));
    assert_eq!(wallet.purse, before.purse);
    assert_eq!(wallet.bank, before.bank);
    wallet
        .destroy(CoinDestroy {
            coin: Coin::Platinum,
            amount: 4,
        })
        .unwrap();
    assert!(wallet.cursor.is_empty());
}

#[test]
fn eqmacs_move_is_the_same_five_words_in_its_own_opcode() {
    let transfer = CoinTransfer {
        from: CoinPlace::Purse,
        to: CoinPlace::Bank,
        coin: Coin::Gold,
        into: Coin::Platinum,
        amount: 11,
    };
    let eqmac = transfer.encode_eqmac().unwrap();
    assert_eq!(eqmac.opcode, EQMAC_MOVE_OPCODE);
    assert_eq!(eqmac.body, transfer.encode().unwrap().body);
    // TAKP takes 10 of the 11 gold and adds 1 platinum, as `amounts`
    // counts.
    assert_eq!(transfer.amounts(), (10, 1));
    assert!(CoinTransfer {
        amount: 0,
        ..transfer
    }
    .encode_eqmac()
    .is_err());
}

#[test]
fn a_move_is_five_signed_words_in_the_servers_numbering() {
    let transfer = CoinTransfer {
        from: CoinPlace::Purse,
        to: CoinPlace::Cursor,
        coin: Coin::Gold,
        into: Coin::Gold,
        amount: 12,
    };
    let packet = transfer.encode().unwrap();
    assert_eq!(packet.opcode, MOVE_OPCODE);
    assert_eq!(
        packet.body,
        [1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 12, 0, 0, 0]
    );
    let into_trade = CoinTransfer {
        from: CoinPlace::Cursor,
        to: CoinPlace::Trade,
        coin: Coin::Copper,
        into: Coin::Platinum,
        ..transfer
    };
    assert_eq!(
        into_trade.encode().unwrap().body[..16],
        [0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0]
    );
    for refused in [
        CoinTransfer {
            amount: 0,
            ..transfer
        },
        CoinTransfer {
            to: CoinPlace::Purse,
            ..transfer
        },
        CoinTransfer {
            amount: u32::MAX,
            ..transfer
        },
    ] {
        assert!(refused.encode().is_err(), "{refused:?}");
    }
}

#[test]
fn a_change_of_kind_moves_only_whole_coins() {
    let exchange = |coin, into, amount| {
        CoinTransfer {
            from: CoinPlace::Cursor,
            to: CoinPlace::Bank,
            coin,
            into,
            amount,
        }
        .amounts()
    };
    assert_eq!(exchange(Coin::Gold, Coin::Platinum, 11), (10, 1));
    assert_eq!(exchange(Coin::Gold, Coin::Platinum, 9), (0, 0));
    assert_eq!(exchange(Coin::Platinum, Coin::Copper, 2), (2, 2000));
    assert_eq!(exchange(Coin::Silver, Coin::Silver, 7), (7, 7));
}

#[test]
fn a_wallet_moves_only_what_a_place_holds() {
    let mut wallet = Wallet {
        purse: Some(Coins {
            gold: 12,
            ..Coins::default()
        }),
        bank: Some(Coins::default()),
        ..Wallet::default()
    };
    let pick_up = CoinTransfer {
        from: CoinPlace::Purse,
        to: CoinPlace::Cursor,
        coin: Coin::Gold,
        into: Coin::Gold,
        amount: 11,
    };
    wallet.apply(pick_up).unwrap();
    assert_eq!(wallet.cursor.of(Coin::Gold), 11);
    assert_eq!(wallet.purse.unwrap().of(Coin::Gold), 1);
    assert!(wallet.apply(pick_up).is_err(), "only one gold is left");
    // The wire names the offered count, even when conversion leaves a remainder.
    let conversion = CoinTransfer {
        from: CoinPlace::Cursor,
        to: CoinPlace::Bank,
        into: Coin::Platinum,
        ..pick_up
    };
    let before = wallet;
    assert_eq!(
        wallet.apply(CoinTransfer {
            amount: 19,
            ..conversion
        }),
        Err("You do not have that many coins there")
    );
    assert_eq!(wallet, before);
    // Into the bank's platinum: one platinum arrives, one gold stays.
    wallet.apply(conversion).unwrap();
    assert_eq!(wallet.bank.unwrap().of(Coin::Platinum), 1);
    assert_eq!(wallet.cursor.of(Coin::Gold), 1);
    // Never more of a kind than the servers' signed count holds.
    let mut full = Wallet {
        purse: Some(Coins {
            platinum: 1,
            ..Coins::default()
        }),
        bank: Some(Coins {
            platinum: i32::MAX.unsigned_abs(),
            ..Coins::default()
        }),
        ..Wallet::default()
    };
    assert_eq!(
        full.apply(CoinTransfer {
            from: CoinPlace::Purse,
            to: CoinPlace::Bank,
            coin: Coin::Platinum,
            into: Coin::Platinum,
            amount: 1,
        }),
        Err("That place cannot hold so many coins")
    );
    assert_eq!(full.purse.unwrap().platinum, 1);
    // Too few to change kind, or to a place not known yet.
    let mut unknown = Wallet::default();
    assert!(unknown
        .apply(CoinTransfer {
            amount: 1,
            ..pick_up
        })
        .is_err());
}

#[test]
fn purchases_and_loot_change_the_purse_kind_by_kind_as_servers_do() {
    let coins = |platinum, gold, silver, copper| Coins {
        platinum,
        gold,
        silver,
        copper,
    };
    let paid = |purse, price| {
        let mut wallet = Wallet {
            purse: Some(purse),
            ..Wallet::default()
        };
        wallet.pay(price);
        wallet.purse.unwrap()
    };
    // Copper first: the live check's purchase at a local server.
    assert_eq!(paid(coins(0, 2, 17, 62), 10), coins(0, 2, 17, 52));
    // Then silver, the change coming back in copper.
    assert_eq!(paid(coins(0, 1, 3, 0), 25), coins(0, 1, 0, 5));
    // A platinum covering the rest comes back as every smaller kind.
    assert_eq!(paid(coins(2, 0, 0, 4), 129), coins(1, 8, 7, 5));
    assert_eq!(paid(coins(1, 0, 0, 5), 5), coins(1, 0, 0, 0));
    // A purse that cannot cover the price was wrong; it empties.
    assert_eq!(paid(coins(0, 0, 9, 9), 500), Coins::default());
    let mut wallet = Wallet {
        purse: Some(coins(0, 2, 17, 52)),
        ..Wallet::default()
    };
    wallet.add_to_purse(coins(0, 0, 12, 3));
    assert_eq!(wallet.purse, Some(coins(0, 2, 29, 55)));
    // Nothing is known before admission, and nothing is guessed.
    let mut unknown = Wallet::default();
    unknown.add_to_purse(coins(0, 1, 0, 0));
    unknown.pay(1);
    assert_eq!(unknown.purse, None);
}

#[test]
fn the_profile_says_what_is_on_the_cursor_and_in_the_bank() {
    let mut profile = vec![0; 19592];
    profile[4448..4452].copy_from_slice(&7u32.to_le_bytes());
    profile[13148..13152].copy_from_slice(&9u32.to_le_bytes());
    let (cursor, bank) = titanium_elsewhere(&profile).unwrap();
    assert_eq!(cursor.of(Coin::Gold), 7);
    assert_eq!(bank.of(Coin::Copper), 9);
    assert!(!cursor.is_empty() && Coins::default().is_empty());
    assert!(titanium_elsewhere(&profile[1..]).is_err());
}

#[test]
fn rof2s_coin_moves_are_the_same_five_words_in_its_own_opcode() {
    let transfer = CoinTransfer {
        from: CoinPlace::Purse,
        to: CoinPlace::Bank,
        coin: Coin::Gold,
        into: Coin::Platinum,
        amount: 11,
    };
    let rof2 = transfer.encode_rof2().unwrap();
    assert_eq!(rof2.opcode, 0x0bcf);
    assert_eq!(rof2.body, transfer.encode().unwrap().body);
    assert!(CoinTransfer {
        amount: 0,
        ..transfer
    }
    .encode_rof2()
    .is_err());
}
