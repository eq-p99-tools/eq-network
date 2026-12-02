//! The local Titanium return when the admitted player's soles pass the zone's lowest height.
use super::{
    Admitted, ClientCommand, Handled, Message, Out, Position, Refused, World, WorldEvent,
    ZoningAnswer,
};
use eq_network_game::{zones::ZoneDescription, GameDialect};

#[cfg(test)]
mod tests;

/// Titanium zone-header values used by the current admission.
#[derive(Clone, Copy, Debug)]
pub(in crate::client::session) struct Header {
    lowest: f32,
    safe: [f32; 3],
    classic_reduced: bool,
}

impl Header {
    pub(in crate::client::session) fn from_zone(zone: &ZoneDescription) -> Option<Self> {
        if !zone.underworld.is_finite() || !zone.safe_point.into_iter().all(f32::is_finite) {
            return None;
        }
        Some(Self {
            lowest: zone.underworld,
            safe: zone.safe_point,
            classic_reduced: zone.classic_model_scale_flag? != 0,
        })
    }
}

pub(super) fn check(
    points: &super::zoning::ZonePoints,
    stamp: super::Stamp,
    world: &mut World,
    out: &mut Out<'_, '_>,
) -> Handled {
    let titanium = match out.wire.dialect() {
        GameDialect::Titanium => true,
        GameDialect::EqMac | GameDialect::Rof2 => false,
    };
    Refused::unless(
        titanium && world.ready() && !world.motion_held(),
        "underworld check outside an active Titanium admission",
    )?;
    if let Some(reason) = super::super::actions::stale(
        &ClientCommand::Zoning(stamp.on(super::ZoningCommand::CheckUnderworld)),
        world.session_id(),
        out.now,
    ) {
        return Err(Refused::because(reason).into());
    }
    let header = world
        .underworld
        .ok_or_else(|| Refused::because("no admitted Titanium zone header"))?;
    let player = world
        .player
        .as_ref()
        .ok_or_else(|| Refused::because("no admitted player"))?;
    let spawn_id = player.spawn_id;
    let from = world
        .body
        .position()
        .ok_or_else(|| Refused::because("no admitted position"))?;
    let stand = world
        .pad_boundaries()
        .and_then(|geometry| geometry.underworld_stand(player, header.classic_reduced))
        .filter(|stand| stand.is_finite() && *stand > 0.)
        .ok_or_else(|| Refused::because("no eligible underworld crossing"))?;
    let packet = world
        .body
        .underworld_report(header.lowest, stand)
        .map_err(Refused::by_rule)?;
    // In zone 0x47 the native client looks up numbered entry 11, independent of its WLD region.
    if world.zone.0 == 0x47 && points.get(11).is_some() {
        let route = points
            .crossing(
                &super::zoning::ZoneLineDestination::Reference(11),
                from,
                *world.zone,
            )
            .map_err(Refused::by_rule)?;
        super::Transfers::cross(route, stamp.created, world, out)?;
        return Ok(());
    }
    let [x, y, z] = header.safe;
    let landing = Position {
        x,
        y,
        z,
        heading: from.heading,
    };
    out.send(&packet)?;
    world.server_places_player();
    world.correct_own(landing, out.now)?;
    world.happened(Message::Event(WorldEvent::ZoningAnswer(Admitted {
        session_id: world.session_id(),
        event: ZoningAnswer::UnderworldReturn {
            spawn_id,
            from,
            landing,
        },
    })));
    out.log.diagnostic(
        "Underworld: submitted the local player's report and moved to the zone safe point".into(),
    )?;
    Ok(())
}
