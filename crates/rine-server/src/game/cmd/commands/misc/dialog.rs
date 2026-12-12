//! /dialog show and clear (`DialogCommand`) plus `ServerboundCustomClickActionPacket`
//! (`S_CUSTOM_CLICK_ACTION`) handling and datapack custom dialog resolution.

use super::tracker::Tracker;
use crate::game::cmd::{Commands, Ctx};
use crate::game::Game;
use crate::out;
use rine_command::args::misc::IdOrInline;
use rine_command::args::Arg;
use rine_command::{CmdError, CmdResult};
use rine_protocol::nbt::Tag;
use uuid::Uuid;

/// Recorded custom click action from a player clicking a dialog or text component button.
#[derive(Clone, Debug)]
pub struct CustomClickRecord {
    pub player_uuid: Uuid,
    pub player_name: String,
    pub action_id: String,
    pub payload: Option<Tag>,
    pub tick: u64,
}

#[derive(Default)]
pub struct DialogState {
    pub recent_clicks: Vec<CustomClickRecord>,
}

impl DialogState {
    pub fn record(&mut self, rec: CustomClickRecord) {
        if self.recent_clicks.len() >= 64 {
            self.recent_clicks.remove(0);
        }
        self.recent_clicks.push(rec);
    }
}

pub fn register(c: &mut Commands) {
    c.exec("dialog show targets dialog", show);
    c.exec("dialog clear targets", clear);
}

fn show(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let holder = match x.arg("dialog")? {
        Arg::IdOrInline(v) => v.clone(),
        _ => return Err(CmdError::key("command.unknown.argument")),
    };
    let body = show_packet(x.g, &holder)?;
    let mut t = Tracker::new();
    for slot in slots {
        if let Some(p) = x.g.player(slot) {
            p.send(body.clone());
        }
        t.track(slot, 1);
    }
    t.send(x, None, "commands.dialog.show.single", "commands.dialog.show.multiple", &[])
}

fn clear(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let body = out::clear_dialog();
    let mut t = Tracker::new();
    for slot in slots {
        if let Some(p) = x.g.player(slot) {
            p.send(body.clone());
        }
        t.track(slot, 1);
    }
    t.send(x, None, "commands.dialog.clear.single", "commands.dialog.clear.multiple", &[])
}

/// `ClientboundShowDialogPacket` resolving static `rine_data`, datapack
/// `data/<ns>/dialog/*.json` entries, and inline SNBT dialogs.
fn show_packet(g: &Game, holder: &IdOrInline) -> CmdResult<bytes::BytesMut> {
    match holder {
        IdOrInline::Id(name) => {
            if let Some(tag) = g.cs.datapack.dialog(name) {
                return Ok(out::show_dialog_inline(tag));
            }
            if let Some(id) = rine_data::get().registries.id("minecraft:dialog", name) {
                return Ok(out::show_dialog_ref(id));
            }
            Err(CmdError::key("argument.id.invalid"))
        }
        IdOrInline::Inline(tag) => Ok(out::show_dialog_inline(tag)),
    }
}

/// Handles `ServerboundCustomClickActionPacket` (`S_CUSTOM_CLICK_ACTION`)
/// from a player in Play phase: logs the action, stores it in `g.cs.dialog`,
/// and dispatches to plugins / command hooks.
pub fn handle_custom_click_action(g: &mut Game, slot: usize, action_id: &str, payload: Option<Tag>) {
    let Some((uuid, name)) = g
        .players
        .get(slot)
        .and_then(|p| p.as_ref())
        .map(|p| (p.uuid, p.name.clone()))
    else {
        return;
    };
    tracing::debug!(
        player = %name,
        action_id = %action_id,
        has_payload = payload.is_some(),
        "custom click action received"
    );
    g.cs.dialog.record(CustomClickRecord {
        player_uuid: uuid,
        player_name: name.clone(),
        action_id: action_id.to_string(),
        payload: payload.clone(),
        tick: g.tick,
    });
    let payload_snbt = payload.as_ref().map(rine_command::args::snbt::to_snbt);
    crate::game::plugins::check(
        g.plugins.as_ref(),
        rine_plugin::SyncKind::CustomClickAction,
        rine_plugin::Event::CustomClickAction {
            name,
            action_id: action_id.to_string(),
            payload_snbt,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datapack_dialog_normalizes_missing_namespace_and_formats_snbt_payload() {
        let mut g = crate::game::redstone::game_tests::setup("dialog-dp-snbt");
        g.cs.datapack
            .dynamic_registries
            .entry("minecraft:dialog".into())
            .or_default()
            .insert(
                "minecraft:welcome".into(),
                Tag::compound()
                    .with("type", Tag::String("minecraft:notice".into()))
                    .with("title", Tag::String("Hi".into())),
            );
        assert!(show_packet(&g, &IdOrInline::Id("welcome".into())).is_ok());
        assert!(show_packet(&g, &IdOrInline::Id("minecraft:welcome".into())).is_ok());

        let payload = Tag::compound().with("choice", Tag::String("yes".into())).with("n", Tag::Int(3));
        let snbt = rine_command::args::snbt::to_snbt(&payload);
        assert!(snbt.contains("choice:\"yes\"") && snbt.contains("n:3"));
        assert!(!snbt.contains("Compound"));
    }
}
