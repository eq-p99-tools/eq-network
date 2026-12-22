//! Using abilities: the session refuses, with the reason, an ability its
//! server type does not list, what servers would ignore without a word (an
//! unknown skill, no target, a target out of reach) and what they would
//! answer only with a complaint (a timer still running), and sends the rest.
//! It refuses a bandaging too where the server would take the bandage for
//! nothing (no one it could bandage, or a player too far away) or answer as
//! if the player had moved (no bandage at all).
//! It keeps the generation's unmodified recovery waits and tells
//! the host which abilities are offered and when a timer starts.
mod class_tools;
mod self_bandage;

use super::{
    actions::Resource,
    feature::{Feature, Handled, Out, World},
    ClientCommand, ClientEvent,
};
use anyhow::Result;
use eq_network_game::{abilities::AbilityAnswer, stamp::Admitted};
use eq_network_game::{abilities::SkillCommand, stamp::Stamp, stamp::Stamped};
use eq_network_game::{
    abilities::{eqmac, in_melee_range, player_size, Ability, Body, Recovery},
    appearance::AppearanceChange,
    bind_wound::{self, strings, BindWoundUpdate},
    inventory::InventoryUpdate,
    message::Message,
    request::Request,
    world::{PlayerState, Position, PostureState, SpawnKind, WorldEvent},
    GameDialect,
};
use std::{collections::BTreeMap, time::Instant};

/// Uses abilities and keeps their recovery timers.
pub(super) struct Abilities {
    /// The abilities the server type lists; the rest are refused.
    listed: &'static [Ability],
    /// When each timer the player started runs out.
    ready: BTreeMap<Recovery, Instant>,
    /// Set only by the server's own appearance or cancellation.
    sneaking: bool,
    self_bandage: Option<self_bandage::SelfBandage>,
    /// The same result window bounds the kneel and any stock wait.
    bandaging: Option<Bandaging>,
    /// Until when the player is fishing, by the Titanium program's own
    /// two-second flag, apart from Fishing's recovery (read R14 section 4).
    fishing_until: Option<Instant>,
    /// Outstanding Titanium Begging and Pick Pockets requests in this admission.
    pending_asks: u32,
}

struct Bandaging {
    actor: u16,
    expires: Instant,
}

struct CheckedBandage {
    actor: u16,
    receiver: u16,
    target: Option<String>,
    stock: BTreeMap<eq_network_game::inventory::InventorySlot, u32>,
}

impl Default for Abilities {
    /// Every ability listed.
    fn default() -> Self {
        Self::new(&Ability::ALL)
    }
}

/// Why the player cannot use an ability now: this library's words, and the
/// official client's string with what it names where that client words the
/// refusal itself.
struct Refusal {
    reason: String,
    official: Option<(u32, Vec<String>)>,
}

impl From<&'static str> for Refusal {
    fn from(reason: &'static str) -> Self {
        Self {
            reason: reason.into(),
            official: None,
        }
    }
}

impl Refusal {
    /// A refusal the official client words itself.
    fn official(reason: impl Into<String>, string_id: u32, arguments: Vec<String>) -> Self {
        Self {
            reason: reason.into(),
            official: Some((string_id, arguments)),
        }
    }
}

/// Tells the host that an ability was refused, and why.
fn refuse(
    session_id: u64,
    ability: Ability,
    refusal: Refusal,
    out: &mut Out<'_, '_>,
) -> Result<()> {
    let (string_id, arguments) = refusal
        .official
        .map_or((None, Vec::new()), |(id, arguments)| (Some(id), arguments));
    let diagnostic = format!("{ability:?} refused: {}", refusal.reason);
    out.log
        .send(ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
            session_id,
            event: AbilityAnswer::Refused {
                reason: refusal.reason,
                string_id,
                arguments,
            },
        })))?;
    out.log.diagnostic(diagnostic)
}

/// The official client's string (`eqstr_us.txt`) refusing an ability with
/// no target.
const SELECT_A_TARGET: u32 = 5825;
/// Its string refusing a target out of melee reach.
const OUT_OF_REACH: u32 = 124;

/// Why the player cannot use the ability on their target, if they cannot.
#[expect(
    clippy::match_same_arms,
    reason = "each RoF2 arm stays its own until a read of its program replaces it (6.489)"
)]
fn target_refusal(
    ability: Ability,
    dialect: GameDialect,
    world: &World,
    (own_id, position, player): (u16, Position, &PlayerState),
) -> Option<Refusal> {
    let Some((target_id, target)) = world
        .target
        .and_then(|id| world.spawns.visible(id).map(|spawn| (id, spawn)))
    else {
        // The official client says so in its own words (eqstr 5825).
        return Some(Refusal::official(
            "Select a target for that first",
            SELECT_A_TARGET,
            Vec::new(),
        ));
    };
    // Servers taunt only an NPC, ignoring anything else after starting the
    // timer; a strike may also hit another player where the server allows it.
    let fits = match target.kind {
        SpawnKind::Npc => true,
        SpawnKind::Player => ability.strikes(),
        _ => false,
    };
    if target_id == own_id || !fits {
        return Some("You cannot use that on your target".into());
    }
    // Taunt reaches 150 units, and the server says so itself beyond that.
    match dialect {
        GameDialect::Titanium if !ability.strikes() => return None,
        // Titanium's, inferred for RoF2 (6.489).
        GameDialect::Rof2 if !ability.strikes() => return None,
        GameDialect::Titanium | GameDialect::EqMac => {}
        // Titanium's, inferred for RoF2 (6.489).
        GameDialect::Rof2 => {}
    }
    match dialect {
        GameDialect::Titanium => {}
        // Titanium's, inferred for RoF2 (6.489).
        GameDialect::Rof2 => {}
        GameDialect::EqMac => {
            return (!eqmac::in_melee_range(position, target.position)).then(|| {
                Refusal::official("Your target is out of reach", OUT_OF_REACH, Vec::new())
            });
        }
    }
    // The player's own spawn carries the size the server gave them by race,
    // which counts for reach.
    let size = world
        .player_size()
        .unwrap_or_else(|| player_size(player.race));
    let own = Body {
        race: player.race,
        size,
        x: position.x,
        y: position.y,
    };
    let theirs = Body {
        race: target.race,
        size: target.size,
        x: target.position.x,
        y: target.position.y,
    };
    // The official client's own words for this are eqstr 124.
    (!in_melee_range(own, theirs))
        .then(|| Refusal::official("Your target is out of reach", OUT_OF_REACH, Vec::new()))
}

/// The existing ordinary bandage receiver rule. Callers own explicit-selection policy.
fn bandage_receiver(
    world: &World,
    (own_id, position): (u16, Position),
    reaches: &eq_network_game::reach::Reaches,
) -> Result<(u16, Option<String>), Refusal> {
    let Some(target_id) = (*world.target).filter(|id| *id != own_id) else {
        return Ok((own_id, None));
    };
    let Some(target) = world
        .spawns
        .visible(target_id)
        .filter(|spawn| matches!(spawn.kind, SpawnKind::Player))
    else {
        return Err(Refusal::official(
            "You can bandage only a player",
            strings::NOT_A_PLAYER,
            Vec::new(),
        ));
    };
    // The client checks horizontal reach. The server judges completion.
    if !reaches.bandage.admits(position, target.position) {
        let name = target.name.clone();
        return Err(Refusal::official(
            format!("{name} is too far away to bandage"),
            reaches.too_far_to_bandage,
            vec![name],
        ));
    }
    Ok((target_id, Some(target.name.clone())))
}

impl Abilities {
    /// The abilities a server type lists.
    pub(super) fn new(listed: &'static [Ability]) -> Self {
        Self {
            listed,
            ready: BTreeMap::new(),
            sneaking: false,
            self_bandage: None,
            bandaging: None,
            fishing_until: None,
            pending_asks: 0,
        }
    }

    /// The bandager waits independently for result and stock evidence, for either receiver.
    pub(super) fn with_self_bandage(listed: &'static [Ability]) -> Self {
        Self {
            self_bandage: Some(self_bandage::SelfBandage::default()),
            ..Self::new(listed)
        }
    }

    /// The admitted player and where they are, if the server type lists the
    /// ability and the player has it.
    fn usable<'w>(
        &self,
        ability: Ability,
        world: &'w World,
        dialect: GameDialect,
    ) -> Result<((u16, Position), &'w PlayerState), Refusal> {
        if !self.listed.contains(&ability) {
            return Err("Not available on this server".into());
        }
        let Some((at, player)) = world.player_at().zip(world.player.as_ref()) else {
            return Err("Not in the zone yet".into());
        };
        let skills = player.skills.as_deref().unwrap_or_default();
        let known = match dialect {
            GameDialect::Titanium => {
                // Titanium 0x41b116..0x41b14c reads the raw skill directly for
                // an NPC or alternative profile, before the racial check.
                let raw_only = ability == Ability::Hide
                    && (player.titanium_profile_type != Some(0)
                        || !world.spawns.is_own_player(player.spawn_id));
                ability.known(skills, player.race) && (!raw_only || skills.get(29) != Some(&0))
            }
            // Titanium's, inferred for RoF2 (6.489).
            GameDialect::Rof2 => ability.known(skills, player.race),
            GameDialect::EqMac => eqmac::known(ability, skills, player.race, player.class),
        };
        if !known {
            return Err("You do not have that ability".into());
        }
        Ok((at, player))
    }

    /// Whether the ability's timer still runs.
    fn waiting(&self, ability: Ability, now: Instant) -> bool {
        ability
            .recovery()
            .and_then(|recovery| self.ready.get(&recovery))
            .is_some_and(|ready| now < *ready)
    }

    /// The target the ability's packet names, which only a strike or taunt
    /// needs, or why the player cannot use it now.
    #[expect(
        clippy::match_same_arms,
        reason = "each RoF2 arm stays its own until a read of its program replaces it (6.489)"
    )]
    fn aim(
        &self,
        ability: Ability,
        world: &World,
        now: Instant,
        dialect: GameDialect,
    ) -> Result<Option<u16>, Refusal> {
        let ((own_id, position), player) = self.usable(ability, world, dialect)?;
        match dialect {
            GameDialect::Titanium => {}
            // Titanium's, inferred for RoF2 (6.489).
            GameDialect::Rof2 => {}
            GameDialect::EqMac => {
                self.eqmac_refusal(ability, world, player)?;
            }
        }
        if ability.at_target() {
            if let Some(refusal) =
                target_refusal(ability, dialect, world, (own_id, position, player))
            {
                return Err(refusal);
            }
        }
        if self.waiting(ability, now) {
            return Err("Ability recovery time not yet met.".into());
        }
        Ok(**world.target)
    }

    /// Refuse known `EQMac` prerequisites before sending or changing posture.
    fn eqmac_refusal(
        &self,
        ability: Ability,
        world: &World,
        player: &PlayerState,
    ) -> Result<(), Refusal> {
        if ability == Ability::Forage && world.posture.current() == Some(PostureState::Sitting) {
            return Err("You must stand to forage".into());
        }
        if ability == Ability::Sneak && self.sneaking {
            return Err("You are already sneaking".into());
        }
        // The program's Tracking press does nothing while byte [0x8092d8] is
        // set (TAKP program read row 10d), inferred to be a trade or give
        // window; it says nothing, and these words are ours (6.619).
        if ability == Ability::Tracking && world.exchange.is_some() {
            return Err("You cannot track while trading".into());
        }
        let equipment = match ability {
            Ability::Bash if ![2, 9, 10].contains(&player.race) => {
                Some((14, 8, "You need a shield to bash"))
            }
            Ability::Backstab => Some((13, 2, "You need a piercing weapon to backstab")),
            _ => None,
        };
        if let Some((slot, item_type, reason)) = equipment {
            let inventory = &world.inventory;
            if !inventory.received() || inventory.stale() {
                return Err("Equipment is not known yet".into());
            }
            if inventory
                .items()
                .get(&eq_network_game::inventory::InventorySlot(slot))
                .is_none_or(|item| item.rules.item_type != item_type)
            {
                return Err(reason.into());
            }
        }
        Ok(())
    }

    /// Whom the player would bandage, with the name the host hears (none for
    /// the player themselves), or why they cannot: their target if it is
    /// another player close by, and themselves without one.
    fn bandage(
        &self,
        world: &World,
        now: Instant,
        reaches: &eq_network_game::reach::Reaches,
    ) -> Result<(u16, Option<String>), Refusal> {
        let ((own_id, position), _) =
            self.usable(Ability::BindWound, world, GameDialect::Titanium)?;
        if self.waiting(Ability::BindWound, now) || self.bandaging.is_some() {
            return Err("You are bandaging already".into());
        }
        // The server takes a bandage worn or carried, in a bag or not.
        let carried = world.inventory.items().iter().any(|(slot, item)| {
            item.rules.item_type == bind_wound::BANDAGE
                && (slot.is_equipment() || slot.is_carried())
        });
        if !carried {
            return Err(Refusal::official(
                "You have no bandage",
                strings::NO_BANDAGES,
                Vec::new(),
            ));
        }
        bandage_receiver(world, (own_id, position), reaches)
    }

    fn use_ability(
        &mut self,
        (session_id, ability): (u64, Ability),
        world: &mut World,
        out: &mut Out<'_, '_>,
        now: Instant,
    ) -> Result<()> {
        if ability == Ability::BindWound {
            if let Some(state) = &self.self_bandage {
                let checked = self
                    .usable(ability, world, GameDialect::Titanium)
                    .and_then(|((actor, position), _)| {
                        let stock = state.check(world, actor)?;
                        let (receiver, target) =
                            bandage_receiver(world, (actor, position), out.wire.reaches())?;
                        Ok(CheckedBandage {
                            actor,
                            receiver,
                            target,
                            stock,
                        })
                    })
                    .and_then(|checked| {
                        // The official client waits out the whole button
                        // time since the last use, however the bandaging ended.
                        if self.waiting(ability, now) {
                            Err("You are bandaging already".into())
                        } else {
                            Ok(checked)
                        }
                    });
                let CheckedBandage {
                    actor,
                    receiver,
                    target,
                    stock,
                } = match checked {
                    Ok(checked) => checked,
                    Err(refusal) => return refuse(session_id, ability, refusal, out),
                };
                self.send(session_id, ability, Some(receiver), out, now)?;
                if let Some(state) = &mut self.self_bandage {
                    state.submitted(actor, stock);
                }
                self.bandage_sent(world, out, now)?;
                world.happened(Message::Event(WorldEvent::Inventory(
                    InventoryUpdate::BandageStockPending(true),
                )));
                let requested = target.map_or(BindWoundUpdate::RequestedSelf, |name| {
                    BindWoundUpdate::Started { target: Some(name) }
                });
                return out
                    .log
                    .send(ClientEvent::World(WorldEvent::BindWound(requested)));
            }
            return match self.bandage(world, now, out.wire.reaches()) {
                Ok((spawn_id, target)) => {
                    self.send(session_id, ability, Some(spawn_id), out, now)?;
                    self.bandage_sent(world, out, now)?;
                    out.log.send(ClientEvent::World(WorldEvent::BindWound(
                        BindWoundUpdate::Started { target },
                    )))
                }
                Err(refusal) => refuse(session_id, ability, refusal, out),
            };
        }
        match self.aim(ability, world, now, out.wire.dialect()) {
            Ok(target) => {
                // A player who chose to feign standing (6.454) sends the
                // request alone and stays standing.
                let standing = world
                    .body
                    .options()
                    .is_some_and(|options| options.posture.feign_standing);
                if ability == Ability::FeignDeath && standing {
                    world.posture.hold_feign(out.log)?;
                } else if ability == Ability::FeignDeath {
                    // All refusals precede this intentional stance change.
                    // Lying is visible even when the feign roll fails: both
                    // programs lie down before the feign request (Titanium
                    // read R19 a), and the servers send nothing on success.
                    world
                        .posture
                        .lie_for_feign(world.own_spawn.unwrap_or(0), out)?;
                    if out.wire.dialect().lying().holds_still {
                        world.body.stop_voluntary();
                    }
                }
                // The host hears the press after the request goes, and turns
                // its auto attack off where the generation's press does
                // ([`eq_network_game::feign::LyingRules::press_ends_attack`]).
                self.send(session_id, ability, target, out, now)
            }
            Err(refusal) => refuse(session_id, ability, refusal, out),
        }
    }

    /// Only an accepted press from standing starts a kneel. The target
    /// may be another player, but the posture always belongs to the actor.
    fn bandage_sent(
        &mut self,
        world: &mut World,
        out: &mut Out<'_, '_>,
        now: Instant,
    ) -> Result<()> {
        let Some(actor) = *world.own_spawn else {
            return Ok(());
        };
        let kneel = match out.wire.dialect() {
            GameDialect::Titanium => world.posture.current() == Some(PostureState::Standing),
            GameDialect::EqMac | GameDialect::Rof2 => false,
        };
        if kneel {
            world.posture.kneel_for_bandage(actor, out)?;
            world.body.stop_voluntary();
        }
        if kneel || self.self_bandage.is_some() {
            self.bandaging = Some(Bandaging {
                actor,
                expires: now + self_bandage::RESULT_WINDOW,
            });
        }
        Ok(())
    }

    /// No stand for a seated start, a later posture, or a different actor.
    fn finish_bandage(&mut self, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        let Some(attempt) = self.bandaging.take() else {
            return Ok(());
        };
        if world.is_player(attempt.actor)
            && world.posture.current() == Some(PostureState::Bandaging)
            && !world.lifecycle.blocks_motion()
        {
            world.posture.set(
                attempt.actor,
                eq_network_game::command::Posture::Standing,
                out,
            )?;
        }
        Ok(())
    }

    /// Sends an ability's packet and starts its timer, telling the host.
    fn send(
        &mut self,
        session_id: u64,
        ability: Ability,
        target: Option<u16>,
        out: &mut Out<'_, '_>,
        now: Instant,
    ) -> Result<()> {
        self.send_request(
            (session_id, ability),
            &Request::Ability { ability, target },
            None,
            out,
            now,
        )
    }

    /// Sends the request that uses an ability and starts its timer, telling
    /// the host, with the line the official client prints as it does.
    fn send_request(
        &mut self,
        (session_id, ability): (u64, Ability),
        request: &Request,
        string_id: Option<u32>,
        out: &mut Out<'_, '_>,
        now: Instant,
    ) -> Result<()> {
        out.request_or_end(request)?;
        let reuse = ability.reuse(out.wire.dialect());
        if let Some(recovery) = ability.recovery() {
            self.ready.insert(recovery, now + reuse);
        }
        out.log
            .send(ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
                session_id,
                event: AbilityAnswer::Used {
                    ability,
                    ready_in: reuse,
                    string_id,
                },
            })))?;
        if matches!(request, Request::AskOf { .. }) {
            match out.wire.dialect() {
                GameDialect::Titanium => {
                    self.pending_asks = self.pending_asks.saturating_add(1);
                    self.publish_asks(session_id, out)?;
                }
                GameDialect::EqMac | GameDialect::Rof2 => {}
            }
        }
        Ok(())
    }

    fn publish_asks(&self, session_id: u64, out: &mut Out<'_, '_>) -> Result<()> {
        out.log
            .send(ClientEvent::World(WorldEvent::AbilityAnswer(Admitted {
                session_id,
                event: AbilityAnswer::PendingAsks {
                    count: self.pending_asks,
                },
            })))
    }
}

impl Feature for Abilities {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::Abilities]
    }

    /// Tells the host which abilities this server type offers.
    fn admitted(&mut self, _world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        self.pending_asks = 0;
        out.log
            .send(ClientEvent::World(WorldEvent::AbilitiesOffered(
                self.listed.to_vec(),
            )))
    }

    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(
            command,
            ClientCommand::Skill(Stamped {
                command: SkillCommand::Use { .. },
                ..
            })
        )
    }

    fn holds(&self, _world: &World, _now: Instant) -> Vec<(Resource, &'static str)> {
        let mut holds: Vec<_> = self
            .self_bandage
            .as_ref()
            .filter(|state| state.holds_inventory())
            .map(|_| (Resource::Inventory, "Wait for the bandage stock update"))
            .into_iter()
            .collect();
        if self.pending_asks > 0 {
            holds.push((
                Resource::PendingAsk,
                eq_network_game::abilities::PENDING_ASK_REASON,
            ));
        }
        holds
    }

    fn tick(&mut self, now: Instant, world: &mut World, out: &mut Out<'_, '_>) -> Result<()> {
        if self
            .bandaging
            .as_ref()
            .is_none_or(|attempt| now < attempt.expires)
        {
            return Ok(());
        }
        self.finish_bandage(world, out)?;
        if let Some(state) = &mut self.self_bandage {
            let unsettled_stock = state.expire();
            let stock_uncertain = unsettled_stock.is_some();
            if let Some(update) = unsettled_stock {
                world.happened(Message::Event(WorldEvent::Inventory(update)));
            }
            out.log.send(ClientEvent::World(WorldEvent::BindWound(
                BindWoundUpdate::Unconfirmed { stock_uncertain },
            )))?;
        }
        Ok(())
    }

    fn hears(&self, message: &Message, _world: &World) -> bool {
        matches!(
            message,
            Message::UnwordedAskReply
                | Message::Event(
                    WorldEvent::AskAnswered(_)
                        | WorldEvent::SkillReady(_)
                        | WorldEvent::HideAndSneakEnded
                )
        )
    }

    /// Authoritative reset frees the shared recovery group, not just the
    /// named button. Stealth cancellation changes state, never cooldowns.
    /// A bandaging's end leaves Bind Wound's timer running: the official
    /// client waits it out in full since the last use
    /// ([`Ability::reuse`]).
    fn admit(&mut self, message: &Message, world: &mut World, _now: Instant) -> Result<()> {
        match message {
            Message::Event(WorldEvent::AskAnswered(_)) | Message::UnwordedAskReply => {
                self.pending_asks = self.pending_asks.saturating_sub(1);
            }
            Message::Event(WorldEvent::SkillReady(skill)) => {
                if let Some(recovery) = Ability::from_skill(*skill)
                    .filter(|ability| self.listed.contains(ability))
                    .and_then(Ability::recovery)
                {
                    self.ready.remove(&recovery);
                }
            }
            Message::Event(WorldEvent::Appearance {
                spawn_id,
                change: AppearanceChange::Sneaking(on),
            }) if world.is_player(*spawn_id) => self.sneaking = *on,
            Message::Event(WorldEvent::HideAndSneakEnded) => self.sneaking = false,
            _ => (),
        }
        Ok(())
    }

    fn observe(
        &mut self,
        message: &Message,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Result<()> {
        if let Some(update) = self
            .self_bandage
            .as_mut()
            .and_then(|state| state.observe(message, world))
        {
            world.happened(Message::Event(WorldEvent::Inventory(update)));
        }
        if self_bandage::terminal(message)
            && self
                .bandaging
                .as_ref()
                .is_some_and(|attempt| world.is_player(attempt.actor))
        {
            self.finish_bandage(world, out)?;
        }
        let before = self.pending_asks;
        self.admit(message, world, out.now)?;
        if self.pending_asks != before {
            self.publish_asks(world.session_id(), out)?;
        }
        Ok(())
    }

    fn carry_out(
        &mut self,
        command: &ClientCommand,
        world: &mut World,
        out: &mut Out<'_, '_>,
    ) -> Handled {
        let ClientCommand::Skill(Stamped {
            stamp: Stamp { session_id, .. },
            command:
                SkillCommand::Use {
                    ability,
                    target,
                    in_liquid,
                    ..
                },
        }) = *command
        else {
            return Ok(());
        };
        if session_id != world.session_id() {
            return Ok(refuse(
                session_id,
                ability,
                "Ability belongs to another admission".into(),
                out,
            )?);
        }
        let stale = |target: eq_network_game::targets::TargetState| {
            !target.available || target != world.target.state()
        };
        // An ask with no target shown is refused with the program's line.
        if ((ability.at_target() || ability == Ability::BindWound) && target.is_none_or(stale))
            || (ability.asks() && target.is_some_and(stale))
        {
            return Ok(refuse(
                session_id,
                ability,
                "Target changed or is not ready; choose it again".into(),
                out,
            )?);
        }
        let titanium = match out.wire.dialect() {
            GameDialect::Titanium => true,
            // RoF2's class tools are not read yet.
            GameDialect::EqMac | GameDialect::Rof2 => false,
        };
        if titanium && class_tools::checks(ability) {
            return Ok(self.use_class_tool(
                (session_id, ability),
                in_liquid,
                world,
                out,
                out.now,
            )?);
        }
        Ok(self.use_ability((session_id, ability), world, out, out.now)?)
    }
}

#[cfg(test)]
mod tests;
