//! Enters a zone on a stock `EQEmu` server that serves the `RoF2` client.
//!
//! Run by hand against a server you run or may use, with the settings in the
//! environment; it prints only the kinds of event, never names or addresses:
//!
//! ```console
//! EQ_LIVE_HOST=... EQ_LIVE_PORT=5999 EQ_LIVE_ACCOUNT=... EQ_LIVE_PASSWORD=... \
//!   EQ_LIVE_CHARACTER=... cargo +1.99.0 test -p eq-network --features rof2 \
//!   --test live_rof2 -- --ignored --nocapture
//! ```
#![cfg(feature = "rof2")]

use eq_network::client::{
    CancellationToken, Client, ClientCommand, ClientConfig, ClientEvent, ClientIdentity,
    RunOptions, ServerProtocol,
};
use eq_network::world::{CampStatus, WorldEvent};
use eq_network_game::{
    chat::OutboundChat,
    combat::CombatCommand,
    command::{Posture, PostureCommand},
    movement::{
        MotionAnswer, MotionCommand, MovementMode, MovementRequest, SpeedInputState, SpeedInputs,
        StepCommand,
    },
    stamp::{Stamp, Stamped},
    targets::TargetCommand,
    world::Position,
    zoning::LeaveCommand,
};
use std::{
    env,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

fn setting(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("set {name}"))
}

/// The event's own kind, and the kind of the world event it carries.
fn kind(event: &ClientEvent) -> String {
    let value = serde_json::to_value(event).unwrap();
    let outer = value["type"].as_str().unwrap_or("?").to_owned();
    match value["data"]["type"].as_str() {
        Some(inner) => format!("{outer}/{inner}"),
        None => outer,
    }
}

/// A request to sit, stand or duck, made in the admission it names.
fn posture(session_id: u64, spawn_id: u16, posture: Posture) -> ClientCommand {
    ClientCommand::Posture(Stamped {
        stamp: Stamp::now(session_id),
        command: PostureCommand::Set { spawn_id, posture },
    })
}

/// What the host owes the motion guard after an answer: its speed inputs when
/// asked, and then, once it has a speed, a paced walk if `EQ_LIVE_WALK` is set.
fn answered(
    event: &MotionAnswer,
    entered: Option<(u64, Position)>,
    walked: &AtomicBool,
    choose: &mpsc::Sender<ClientCommand>,
) -> anyhow::Result<()> {
    println!("motion answer {event:?}");

    match (event, entered, env::var("EQ_LIVE_WALK")) {
        // The host owes the guard its speed inputs, as for any
        // generation; a plain rate, no load.
        (MotionAnswer::SpeedInputsRequired { revision }, Some((id, _)), Ok(_)) => {
            choose.send(ClientCommand::Motion(Stamp::now(id).on(
                MotionCommand::SpeedInputs {
                    revision: *revision,
                    report_id: *revision,
                    state: SpeedInputState::Ready(SpeedInputs {
                        eqmac_fatigue: None,
                        rate: 0,
                        weight: 0,
                        capacity: 100,
                    }),
                },
            )))?;
        }
        // Once it has a speed, a paced walk forward from where the
        // zone put the player: a step every 100 ms, each a little
        // under what the speed allows, as a host's frames would
        // be. The guard refuses samples that come too close.
        (
            MotionAnswer::State {
                units_per_second: Some(speed),
                ..
            },
            Some((id, at)),
            Ok(units),
        ) if !walked.swap(true, Ordering::Relaxed) => {
            let (speed, units) = (*speed, units.parse::<f32>().unwrap_or(3.0));
            let sender = choose.clone();
            std::thread::spawn(move || {
                let (sin, cos) = (at.heading / 512.0 * std::f32::consts::TAU).sin_cos();
                let each = speed * 0.1 * 0.8;
                let mut gone = 0.0;
                std::thread::sleep(Duration::from_millis(200));
                while gone < units {
                    gone = (gone + each).min(units);
                    let to = Position {
                        x: at.x + gone * sin,
                        y: at.y + gone * cos,
                        ..at
                    };
                    let step = StepCommand::Move(MovementRequest::new(MovementMode::Forward, to));
                    if sender
                        .send(ClientCommand::Step(Stamp::now(id).on(step)))
                        .is_err()
                    {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
        }
        _ => {}
    }
    Ok(())
}

/// The client and run options the environment describes.
fn connect() -> (Client, RunOptions) {
    let mut config = ClientConfig::for_protocol(
        ServerProtocol::EqEmuRof2,
        setting("EQ_LIVE_ACCOUNT"),
        setting("EQ_LIVE_PASSWORD"),
        "",
        setting("EQ_LIVE_CHARACTER"),
    );
    config.host = setting("EQ_LIVE_HOST");
    config.port = setting("EQ_LIVE_PORT").parse().unwrap();
    let client = Client::new(config, ClientIdentity::new("live-test", "live-test")).unwrap();
    let mut options = RunOptions::default();
    options.reconnect = false;
    options.reconnect_attempts = 0;
    let seconds = env::var("EQ_LIVE_SECONDS")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(15);
    options.zone_duration = Some(Duration::from_secs(seconds));
    (client, options)
}

/// Targets and considers the first spawn that is not the player's own.
/// Chat and `/who all`, each only when its variable is set.
fn send_asked(session_id: u64, choose: &mpsc::Sender<ClientCommand>) -> anyhow::Result<()> {
    if env::var("EQ_LIVE_SAY").is_ok() {
        choose.send(ClientCommand::SendChat(OutboundChat::Say("hi".into())))?;
    }
    if env::var("EQ_LIVE_WHO").is_ok() {
        choose.send(ask_who(session_id))?;
    }
    Ok(())
}

/// A camp, sent only when asked.
fn camp(session_id: u64) -> ClientCommand {
    ClientCommand::Leave(Stamped {
        stamp: Stamp::now(session_id),
        command: LeaveCommand::Camp,
    })
}

/// A `/who all` with no filter.
fn ask_who(session_id: u64) -> ClientCommand {
    ClientCommand::Who(Stamped {
        stamp: Stamp::now(session_id),
        command: eq_network_game::who::WhoCommand::All {
            filter: eq_network_game::who::WhoFilter::default(),
        },
    })
}

/// The answer's count and the first line's numbers, never a name.
fn print_who(list: &eq_network_game::who::WhoList) {
    println!(
        "who answer: count {} heading {} players {}",
        list.count,
        list.heading,
        list.players.len()
    );
    if let Some(player) = list.players.first() {
        println!(
            "first: class {} level {} race {} zone {:?}",
            player.class, player.level, player.race, player.zone
        );
    }
}

fn target_first(
    spawns: &[eq_network::world::SpawnState],
    own: u16,
    entered: Option<(u64, Position)>,
    choose: &mpsc::Sender<ClientCommand>,
) -> anyhow::Result<()> {
    let (Some((session_id, _)), Some(spawn)) =
        (entered, spawns.iter().find(|spawn| spawn.spawn_id != own))
    else {
        return Ok(());
    };
    println!("targeting spawn {}", spawn.spawn_id);
    choose.send(ClientCommand::Target(Stamped {
        stamp: Stamp::now(session_id),
        command: TargetCommand::Select {
            request_id: 1,
            spawn_id: Some(spawn.spawn_id),
            expected_pet: None,
        },
    }))?;
    choose.send(ClientCommand::Combat(Stamped {
        stamp: Stamp::now(session_id),
        command: CombatCommand::Consider {
            own_id: own,
            target_id: spawn.spawn_id,
        },
    }))?;
    Ok(())
}

#[test]
#[ignore = "requires a RoF2 EQEmu server and an account on it"]
fn a_rof2_session_enters_a_zone() {
    let (client, options) = connect();
    let cancel = CancellationToken::default();
    let (choose, commands) = mpsc::channel::<ClientCommand>();
    let logging_out = AtomicBool::new(false);
    let session = AtomicU64::new(0);
    let own = AtomicU32::new(0);
    let entry = std::sync::Mutex::new(None::<(u64, Position)>);
    let walked = AtomicBool::new(false);
    let seen = AtomicU32::new(0);
    let targeted = AtomicBool::new(false);
    let outcome = client.run_with_commands(&cancel, options, &commands, |event| {
        match &event {
            ClientEvent::World(WorldEvent::ServerSelection { selection_id, .. }) => {
                choose.send(ClientCommand::SelectServer {
                    selection_id: *selection_id,
                    index: 0,
                })?;
            }
            ClientEvent::World(WorldEvent::Entered {
                session_id,
                capabilities,
                player,
                ..
            }) => {
                println!("entered; {} capabilities", capabilities.len());
                own.store(u32::from(player.spawn_id), Ordering::Relaxed);
                if env::var("EQ_LIVE_SIT").is_ok() {
                    session.store(*session_id, Ordering::Relaxed);
                    choose.send(posture(*session_id, player.spawn_id, Posture::Sitting))?;
                }
                send_asked(*session_id, &choose)?;
                *entry.lock().unwrap() = Some((*session_id, player.position));
                if env::var("EQ_LIVE_CAMP").is_ok() {
                    choose.send(camp(*session_id))?;
                }
            }
            ClientEvent::World(WorldEvent::Camp(status)) => {
                println!("camp {status:?}");
                if matches!(status, CampStatus::LoggingOut) {
                    logging_out.store(true, Ordering::Relaxed);
                }
            }
            ClientEvent::World(WorldEvent::MotionAnswer(answer)) => {
                let entered = *entry.lock().unwrap();
                answered(&answer.event, entered, &walked, &choose)?;
            }
            ClientEvent::World(WorldEvent::Position {
                spawn_id, position, ..
            }) if own.load(Ordering::Relaxed) == u32::from(*spawn_id) => {
                println!("own position now {position:?}");
            }
            // Only when asked: target and consider the first spawn seen.
            ClientEvent::World(WorldEvent::Spawns(spawns))
                if env::var("EQ_LIVE_TARGET").is_ok()
                    && !targeted.swap(true, Ordering::Relaxed) =>
            {
                let own = u16::try_from(own.load(Ordering::Relaxed)).unwrap();
                target_first(spawns, own, *entry.lock().unwrap(), &choose)?;
            }
            ClientEvent::World(WorldEvent::WhoList(list)) => print_who(list),
            ClientEvent::World(WorldEvent::Inventory(update)) => print_inventory(update),
            ClientEvent::World(WorldEvent::TargetAnswer(answer)) => {
                println!("target answer {:?}", answer.event);
            }
            ClientEvent::World(WorldEvent::Posture { spawn_id, posture }) => {
                println!("posture of {spawn_id}: {posture:?}");
            }
            // Only the kind of line is printed, never its words or names.
            ClientEvent::Record(record) => {
                println!("record {}", record_kind(&record.event));
            }
            ClientEvent::Progress(stage) => println!("stage {stage:?}"),
            ClientEvent::Gap(gap) => println!(
                "gap {:?} opcode {:#06x} {:?} x{} len {}..{} {:?}",
                gap.stage,
                gap.opcode,
                gap.name,
                gap.count,
                gap.min_length,
                gap.max_length,
                gap.kind
            ),
            ClientEvent::Diagnostic(text) => println!("diagnostic {text}"),
            other => println!("event {}", kind(other)),
        }
        // Sitting is undone a while later, so the character is left standing.
        if session.load(Ordering::Relaxed) != 0 && seen.fetch_add(1, Ordering::Relaxed) == 40 {
            let spawn = u16::try_from(own.load(Ordering::Relaxed)).unwrap();
            choose.send(posture(
                session.load(Ordering::Relaxed),
                spawn,
                Posture::Standing,
            ))?;
            println!("stood up");
        }
        Ok(())
    });
    println!("outcome {outcome:?}");
    // A camp ends with the server closing the zone connection once the
    // logout reaches it; anything else must end cleanly.
    let camped_out = logging_out.load(Ordering::Relaxed);
    assert!(outcome.is_ok() || camped_out, "{outcome:?}");
}

/// How many items an update holds and in which places, never their names.
fn print_inventory(update: &eq_network_game::inventory::InventoryUpdate) {
    use eq_network_game::inventory::InventoryUpdate;
    let (label, items) = match update {
        InventoryUpdate::Snapshot(items) => ("snapshot", items),
        InventoryUpdate::Set(items) => ("set", items),
        InventoryUpdate::Cursor(items) => ("cursor", items),
        other => {
            println!(
                "inventory update {}",
                format!("{other:?}").chars().take(12).collect::<String>()
            );
            return;
        }
    };
    let worn = items
        .iter()
        .filter(|item| (0..=21).contains(&item.slot.0))
        .count();
    let carried = items
        .iter()
        .filter(|item| (22..=29).contains(&item.slot.0))
        .count();
    let contents = items
        .iter()
        .filter(|item| (251..=340).contains(&item.slot.0))
        .count();
    let bank = items.iter().filter(|item| item.slot.0 >= 2000).count();
    println!(
        "inventory {label}: {} items, worn/ammo {worn}, carried {carried}, in bags {contents}, bank {bank}",
        items.len()
    );
}

/// What kind of line a record is, without its text.
fn record_kind(event: &eq_network::client::RecordEvent) -> String {
    match event {
        eq_network::client::RecordEvent::Chat(chat) => {
            format!(
                "chat {:?} from opcode {:#06x}",
                chat.channel_name, chat.opcode
            )
        }
        eq_network::client::RecordEvent::DecodeError(_) => "decode error".to_owned(),
        _ => "other".to_owned(),
    }
}
