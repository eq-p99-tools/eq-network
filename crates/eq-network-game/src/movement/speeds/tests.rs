use super::*;

fn player() -> SpeedState {
    SpeedState {
        run: 0.7,
        walk: 0.46,
        level: 50,
        hit_points: Some((500, 500)),
        rate: 0,
        weight: 50,
        capacity: 100,
        sneaking: false,
        ducking: false,
        zone_id: 1,
        swimming_skill: None,
    }
}

fn close(left: f32, right: f32) -> bool {
    (left - right).abs() < 0.05
}

fn running(state: SpeedState) -> Option<f32> {
    eqmac(&state).motion.map(|speeds| speeds.units_per_second)
}

#[test]
fn eqmac_runs_and_walks_as_fast_as_the_program() {
    let speeds = eqmac(&player());
    assert_eq!(speeds.encumbrance, Some((false, 0x3067)));
    let speeds = speeds.motion.unwrap();
    assert_eq!(speeds.diagonal, DiagonalRates::default());
    assert!(close(speeds.units_per_second, 29.9), "{speeds:?}");
    assert_eq!(speeds.animation, 7);
    assert!((speeds.velocity_scale - 0.05).abs() < f32::EPSILON);
    let walk = speeds.walk.unwrap();
    assert!(close(walk.units_per_second, 19.6) && walk.animation == 4);
    let back = speeds.backward.unwrap();
    assert!(close(back.units_per_second, 19.6) && back.animation == -4);
    // Strafing takes the walk speed, the slower of the two.
    let strafe = speeds.strafe.unwrap();
    assert!(close(strafe.units_per_second, 19.6) && strafe.animation == 0);
}

#[test]
fn titanium_strafes_on_the_selected_base_bounded_by_the_running_rate() {
    // R5 audit S1: running strafes at the run speed, walking at the walk
    // speed, times the multiplier, with no modifier.
    let strafe = titanium(&player()).motion.unwrap().strafe.unwrap();
    assert!(close(strafe.units_per_second, 29.9), "{strafe:?}");
    assert!(close(strafe.walk_units_per_second.unwrap(), 19.6));
    assert_eq!(strafe.animation, 0);
    // A slow halves both, without its modifier.
    let slowed = titanium(&SpeedState {
        rate: -40,
        ..player()
    })
    .motion
    .unwrap()
    .strafe
    .unwrap();
    assert!(close(slowed.units_per_second, 29.9 / 2.0), "{slowed:?}");
    assert!(close(slowed.walk_units_per_second.unwrap(), 19.6 / 2.0));
    // Hurt, the multiplier slows both alike.
    let hurt = titanium(&SpeedState {
        hit_points: Some((49, 500)),
        level: 50,
        ..player()
    })
    .motion
    .unwrap()
    .strafe
    .unwrap();
    assert!(close(hurt.units_per_second, 29.9 / 2.0), "{hurt:?}");
    // Sneaking halves both, still on the selected base (read R28).
    let sneaking = titanium(&SpeedState {
        sneaking: true,
        ..player()
    })
    .motion
    .unwrap()
    .strafe
    .unwrap();
    assert!(close(sneaking.units_per_second, 29.9 / 2.0), "{sneaking:?}");
    assert!(close(sneaking.walk_units_per_second.unwrap(), 19.6 / 2.0));
    // `EQMac` strafes on the walk speed only.
    let mac = eqmac(&player()).motion.unwrap().strafe.unwrap();
    assert_eq!(mac.walk_units_per_second, None);
}

#[test]
fn titanium_diagonal_uses_half_the_selected_base_and_preserves_backward_calibration() {
    let state = player();
    let straight = titanium(&state).motion.unwrap();
    let slowed = titanium(&SpeedState { rate: -40, ..state }).motion.unwrap();
    let encumbered = titanium(&SpeedState {
        weight: 150,
        ..state
    })
    .motion
    .unwrap();
    for calibration in [straight, slowed, encumbered] {
        assert!(close(
            calibration.diagonal.run.unwrap(),
            0.35 * EQMAC_UNITS_PER_INPUT
        ));
        assert!(close(
            calibration.diagonal.walk.unwrap(),
            0.23 * EQMAC_UNITS_PER_INPUT
        ));
    }
    assert!(close(
        straight.backward.unwrap().units_per_second,
        0.46 * EQMAC_UNITS_PER_INPUT
    ));
    assert!(slowed.units_per_second < straight.units_per_second);
    assert!(slowed.strafe.unwrap().units_per_second < straight.strafe.unwrap().units_per_second);
    assert!(titanium(&SpeedState {
        rate: -1000,
        ..state
    })
    .motion
    .is_none());
    // Sneaking or ducked, the sideways part is the same (read R28).
    for state in [
        SpeedState {
            sneaking: true,
            ..state
        },
        SpeedState {
            ducking: true,
            ..state
        },
    ] {
        let calibration = titanium(&state).motion.unwrap();
        assert_eq!(calibration.diagonal, straight.diagonal, "{state:?}");
    }
}

#[test]
fn titanium_backs_up_in_water_only_by_the_modifier() {
    let water = |state: SpeedState| {
        titanium(&state)
            .motion
            .unwrap()
            .swim_backward_units_per_second
    };
    // Unbuffed, not at all.
    assert_eq!(water(player()), Some(0.0));
    // A run buff of 50% of the run speed backs up at that modifier.
    let buffed = water(SpeedState {
        rate: 50,
        ..player()
    })
    .unwrap();
    assert!(close(buffed, 0.35 * 42.667), "{buffed}");
    // A slow, which would go the other way, creeps at 0.01.
    let slowed = water(SpeedState {
        rate: -30,
        ..player()
    })
    .unwrap();
    assert!(close(slowed, 0.01 * 42.667), "{slowed}");
    // A root of -1000 or below leaves nothing to calibrate.
    assert!(titanium(&SpeedState {
        rate: -1000,
        ..player()
    })
    .motion
    .is_none());
    // Sneaking keeps the land rule: half the walk speed.
    let sneaking = SpeedState {
        sneaking: true,
        ..player()
    };
    let land = titanium(&sneaking).motion.unwrap().backward.unwrap();
    assert!(close(water(sneaking).unwrap(), land.units_per_second));
    assert!(close(land.units_per_second, 0.23 * 42.667));
    // `EQMac`'s rule is unread: it backs up in water as any stroke.
    assert_eq!(
        eqmac(&player())
            .motion
            .unwrap()
            .swim_backward_units_per_second,
        None
    );
}

#[test]
fn titanium_moves_a_ducking_player_at_the_sneaking_speeds() {
    // Read R23: ducking takes the sneaking branch of 0x4a1d74, forward
    // on half the walk speed whatever the run flag, the buffs' modifier
    // added in full after the halving, back on the land rule in water,
    // and the strafe halved.
    for state in [
        player(),
        SpeedState {
            rate: 50,
            ..player()
        },
        SpeedState {
            rate: -40,
            ..player()
        },
        SpeedState {
            rate: -90,
            ..player()
        },
        SpeedState {
            hit_points: Some((49, 500)),
            ..player()
        },
        SpeedState {
            weight: 150,
            ..player()
        },
    ] {
        let ducking = titanium(&SpeedState {
            ducking: true,
            ..state
        });
        let sneaking = titanium(&SpeedState {
            sneaking: true,
            ..state
        });
        assert_eq!(ducking, sneaking, "{state:?}");
        assert_ne!(ducking.motion, titanium(&state).motion, "{state:?}");
    }
    let ducked = |state: SpeedState| {
        titanium(&SpeedState {
            ducking: true,
            ..state
        })
        .motion
    };
    let plain = ducked(player()).unwrap();
    assert!(close(plain.units_per_second, 0.23 * EQMAC_UNITS_PER_INPUT));
    assert!(close(
        plain.walk.unwrap().units_per_second,
        plain.units_per_second
    ));
    assert!(close(
        plain.backward.unwrap().units_per_second,
        0.23 * EQMAC_UNITS_PER_INPUT
    ));
    assert!(close(
        plain.swim_backward_units_per_second.unwrap(),
        0.23 * EQMAC_UNITS_PER_INPUT
    ));
    let strafe = plain.strafe.unwrap();
    assert!(close(strafe.units_per_second, 0.35 * EQMAC_UNITS_PER_INPUT));
    assert!(close(
        strafe.walk_units_per_second.unwrap(),
        0.23 * EQMAC_UNITS_PER_INPUT
    ));
    assert_eq!(plain.diagonal, titanium(&player()).motion.unwrap().diagonal);
    // A run buff of 50% adds its 0.35 in full to the halved base.
    let buffed = ducked(SpeedState {
        rate: 50,
        ..player()
    })
    .unwrap();
    assert!(close(
        buffed.units_per_second,
        (0.23 + 0.35) * EQMAC_UNITS_PER_INPUT
    ));
    // A slow past the halved base creeps at the 0.01 floor.
    let slowed = ducked(SpeedState {
        rate: -60,
        ..player()
    })
    .unwrap();
    assert!(close(slowed.units_per_second, 0.01 * EQMAC_UNITS_PER_INPUT));
    // A root still moves nothing.
    assert_eq!(
        ducked(SpeedState {
            rate: -1000,
            ..player()
        }),
        None
    );
}

#[test]
fn titanium_strafes_ducked_or_sneaking_on_the_selected_base_halved() {
    // Read R28's table, run 0.7 and walk 0.46, f 1, unmounted, D >= 0:
    // ducked run 0.35, ducked walk 0.23, sneaking run 0.35, sneaking
    // walk 0.23. A negative modifier is the same halving, taken once.
    for (sneaking, ducking) in [(false, true), (true, false), (true, true)] {
        let strafe = |state: SpeedState| {
            titanium(&SpeedState {
                sneaking,
                ducking,
                ..state
            })
            .motion
            .unwrap()
            .strafe
            .unwrap()
        };
        for (state, factor) in [
            (player(), 1.0),
            (
                SpeedState {
                    rate: -40,
                    ..player()
                },
                1.0,
            ),
            (
                SpeedState {
                    hit_points: Some((49, 500)),
                    ..player()
                },
                0.5,
            ),
            (
                SpeedState {
                    hit_points: Some((49, 500)),
                    rate: -40,
                    ..player()
                },
                0.5,
            ),
        ] {
            let rates = strafe(state);
            let (run, walk) = (rates.units_per_second, rates.walk_units_per_second);
            assert!(
                close(run, 0.35 * factor * EQMAC_UNITS_PER_INPUT),
                "{state:?} {rates:?}"
            );
            assert!(
                close(walk.unwrap(), 0.23 * factor * EQMAC_UNITS_PER_INPUT),
                "{state:?} {rates:?}"
            );
        }
    }
    // The Mac-era rule is unchanged: sneaking strafes on half the walk.
    let mac = eqmac(&SpeedState {
        sneaking: true,
        ..player()
    })
    .motion
    .unwrap()
    .strafe
    .unwrap();
    assert!(close(mac.units_per_second, 0.23 * EQMAC_UNITS_PER_INPUT));
    assert_eq!(mac.walk_units_per_second, None);
}

#[test]
fn eqmac_ducking_halves_the_walk_base_for_forward_and_strafe() {
    for (rate, forward) in [(0, 0.23), (50, 0.23 + 0.35)] {
        let ducked = eqmac(&SpeedState {
            ducking: true,
            rate,
            ..player()
        })
        .motion
        .unwrap();
        assert!(close(
            ducked.units_per_second,
            forward * EQMAC_UNITS_PER_INPUT
        ));
        assert!(close(
            ducked.strafe.unwrap().units_per_second,
            0.23 * EQMAC_UNITS_PER_INPUT
        ));
    }
}

#[test]
fn eqmac_ducked_forward_halves_walk_then_multiplies_then_adds_the_spell() {
    // Dry own-spawn forward path, 0x53f337; modifier writer 0x4caaba
    // (program read 2026-11-24). The factor's inputs are unchanged here.
    for (hp, factor) in [((500, 500), 1.0), ((99, 500), 0.75), ((49, 500), 0.5)] {
        for rate in [0, 50, -20, -65, -999] {
            let state = SpeedState {
                ducking: true,
                hit_points: Some(hp),
                rate,
                ..player()
            };
            let modifier = f32::from(rate.max(-65)) * 0.01 * state.run;
            let expected = state.walk * 0.5 * factor + modifier;
            let expected = if expected < 0.0 { 0.01 } else { expected };
            let motion = eqmac(&state).motion.unwrap();
            for actual in [
                motion.units_per_second,
                motion.walk.unwrap().units_per_second,
            ] {
                assert!(
                    (actual / EQMAC_UNITS_PER_INPUT - expected).abs() < 0.000_001,
                    "{state:?}: {actual} versus input {expected}"
                );
            }
        }
    }
}

#[test]
fn eqmac_dry_modifier_clamps_before_scaling_and_root_precedes_the_clamp() {
    for rate in [-65, -90, -999] {
        let state = SpeedState { rate, ..player() };
        let motion = eqmac(&state).motion.unwrap();
        let expected = state.run - 0.65 * state.run;
        assert!((motion.units_per_second / EQMAC_UNITS_PER_INPUT - expected).abs() < 0.000_001);
        let expected_walk = state.walk - 0.65 * state.run;
        assert!(
            (motion.walk.unwrap().units_per_second / EQMAC_UNITS_PER_INPUT - expected_walk).abs()
                < 0.000_001
        );
    }
    for ducking in [false, true] {
        for rate in [-1000, -1001] {
            let result = eqmac(&SpeedState {
                rate,
                ducking,
                ..player()
            });
            assert!(result.rooted);
            assert!(result.motion.is_none());
        }
    }
}

#[test]
fn a_jump_starts_at_the_health_and_weight_factor() {
    let factor = |state: SpeedState| titanium(&state).jump_factor;
    assert!(close(factor(player()), 1.0));
    let hurt = |current| SpeedState {
        hit_points: Some((current, 500)),
        ..player()
    };
    assert!(close(factor(hurt(49)), 0.5));
    assert!(close(factor(hurt(99)), 0.75));
    // Carrying 150 of 100 takes a quarter more; twice the capacity
    // takes all of it.
    assert!(close(
        factor(SpeedState {
            weight: 150,
            ..player()
        }),
        0.75
    ));
    assert!(close(
        factor(SpeedState {
            weight: 250,
            ..hurt(99)
        }),
        0.0
    ));
    assert!(close(eqmac(&hurt(49)).jump_factor, 0.5));
}

#[test]
fn eqmac_slows_a_hurt_player_above_level_3() {
    let at = |hit_points, level| {
        running(SpeedState {
            hit_points: Some(hit_points),
            level,
            ..player()
        })
        .unwrap()
    };
    assert!(close(at((49, 500), 50), 29.9 / 2.0));
    assert!(close(at((99, 500), 50), 29.9 * 0.75));
    assert!(close(at((99, 310), 50), 29.9 * 0.75));
    // 0.33 of the maximum or more, or 100 and up, is unhurt.
    assert!(close(at((99, 290), 50), 29.9));
    assert!(close(at((100, 1000), 50), 29.9));
    // So is anyone up to level 3.
    assert!(close(at((49, 500), 3), 29.9));
    assert!(close(at((49, 500), 4), 29.9 / 2.0));
}

#[test]
fn eqmac_speeds_follow_the_buffs_movement_rate() {
    let rate = |rate| SpeedState { rate, ..player() };
    // A snare takes 35% of the run speed off every input.
    let snared = eqmac(&rate(-50)).motion.unwrap();
    assert!(close(snared.units_per_second, 14.9));
    assert!(close(snared.walk.unwrap().units_per_second, 4.7));
    assert!(close(snared.backward.unwrap().units_per_second, 4.7));
    assert!(close(snared.strafe.unwrap().units_per_second, 9.8));
    // The writer clamps a negative percent before multiplying by run.
    let crawling = eqmac(&rate(-90)).motion.unwrap();
    assert!(close(
        crawling.walk.unwrap().units_per_second,
        0.005 * EQMAC_UNITS_PER_INPUT
    ));
    assert_eq!(crawling.walk.unwrap().animation, 0);
    // A buff adds its rate, up to the cap.
    assert!(close(running(rate(50)).unwrap(), 44.8));
    assert!(close(running(rate(300)).unwrap(), (0.7 + 1.092) * 42.667));
    // A root holds the player.
    assert_eq!(running(rate(-1000)), None);
    assert!(running(rate(-999)).is_some());
}

#[test]
fn titanium_sends_forty_times_the_input_and_slows_everywhere() {
    let speeds = |state: SpeedState| titanium(&state).motion.unwrap();
    let normal = speeds(player());
    assert!(close(normal.units_per_second, 29.9));
    assert_eq!(
        (
            normal.animation,
            normal.walk.unwrap().animation,
            normal.backward.unwrap().animation,
            normal.strafe.unwrap().animation
        ),
        (28, 18, -18, 0)
    );
    // The field moves with the modifier: 0.7 + 0.28 sends 39.
    assert_eq!(
        speeds(SpeedState {
            rate: 40,
            ..player()
        })
        .animation,
        39
    );
    // A slow to the least input sends 0.
    let crawling = speeds(SpeedState {
        rate: -65,
        ..player()
    })
    .walk
    .unwrap();
    assert_eq!(crawling.animation, 0);
    // Zone 151 slows a hurt player on Titanium.
    let hurt = SpeedState {
        hit_points: Some((40, 500)),
        zone_id: 151,
        ..player()
    };
    assert!(close(speeds(hurt).units_per_second, 29.9 / 2.0));
    assert!(close(running(hurt).unwrap(), 29.9));
}

#[test]
fn a_generation_with_a_floor_slows_no_more_than_it() {
    let floored = Generation {
        rate_floor: Some(-65),
        ..EQMAC
    };
    let at = |rate| {
        speeds(floored, &SpeedState { rate, ..player() })
            .motion
            .map(|speeds| speeds.units_per_second)
    };
    // -65% of the run speed off the run speed leaves 0.245.
    assert!(close(at(-65).unwrap(), 0.245 * 42.667));
    assert!(close(at(-90).unwrap(), 0.245 * 42.667));
    assert!(close(at(-999).unwrap(), 0.245 * 42.667));
    // The root comes before the floor.
    assert_eq!(at(-1000), None);
}

#[test]
fn eqmac_slows_a_sneaking_or_overloaded_player_except_in_zone_151() {
    let sneaking = eqmac(&SpeedState {
        sneaking: true,
        ..player()
    })
    .motion
    .unwrap();
    assert!(close(sneaking.units_per_second, 9.8));
    assert!(close(sneaking.walk.unwrap().units_per_second, 9.8));
    assert!(close(sneaking.backward.unwrap().units_per_second, 9.8));
    assert!(close(sneaking.strafe.unwrap().units_per_second, 9.8));
    let loaded = |weight| SpeedState { weight, ..player() };
    let speeds = eqmac(&loaded(150));
    assert_eq!(speeds.encumbrance, Some((true, 0x3068)));
    assert!(close(speeds.motion.unwrap().units_per_second, 29.9 * 0.75));
    assert_eq!(eqmac(&loaded(100)).encumbrance, Some((false, 0x3067)));
    // Twice the capacity or more holds the player.
    assert_eq!(running(loaded(300)), None);
    // An unknown capacity slows no one.
    assert!(close(
        running(SpeedState {
            capacity: 0,
            ..loaded(300)
        })
        .unwrap(),
        29.9
    ));
    let hurt_and_loaded = SpeedState {
        hit_points: Some((40, 500)),
        ..loaded(150)
    };
    assert!(close(running(hurt_and_loaded).unwrap(), 29.9 * 0.25));
    assert!(close(
        running(SpeedState {
            zone_id: 151,
            ..hurt_and_loaded
        })
        .unwrap(),
        29.9
    ));
}
