//! `CommandSourceStack`: who runs a command, from where, with which
//! rights, and where its output goes. Immutable; `with_*` make copies.

use crate::game::entity::Kind;
use crate::game::Game;
use rine_protocol::nbt::Tag;
use rine_protocol::text::{click_suggest, hover_entity, Content, Text};
use std::sync::{Arc, OnceLock};

/// `CommandResultCallback`.
pub type Callback = Option<Arc<dyn Fn(&mut Game, bool, i32) + Send + Sync>>;

/// `CommandSource`: the output sink.
#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    /// A player, by entity id (survives slot reuse; gone = dropped).
    Player(i32),
    Console,
    /// Source RCON client (`RconConsoleSource`).
    Rcon,
    /// A command block at a position.
    CommandBlock([i32; 3]),
    /// A command block minecart (`MinecartCommandBlock`), by entity id.
    CommandMinecart(i32),
    /// `CommandSource.NULL` (functions, `execute as` targets keep the
    /// original output instead).
    Null,
}

#[derive(Clone)]
pub struct Source {
    pub output: Output,
    pub pos: [f64; 3],
    /// (xRot = pitch, yRot = yaw).
    pub rot: [f32; 2],
    pub dim: &'static str,
    /// Op permission level 0..=4.
    pub level: u8,
    pub text_name: Arc<str>,
    pub display: Arc<Text>,
    /// Executing entity (player or entity id).
    pub entity: Option<i32>,
    pub silent: bool,
    /// Anchor for local coordinates: false feet, true eyes.
    pub anchor_eyes: bool,
    pub callback: Callback,
}

pub const OVERWORLD: &str = "minecraft:overworld";

static SERVER_NAME: OnceLock<Arc<str>> = OnceLock::new();
static SERVER_DISPLAY: OnceLock<Arc<Text>> = OnceLock::new();
static CB_DEFAULT_NAME: OnceLock<Arc<str>> = OnceLock::new();

#[inline]
fn server_name() -> Arc<str> {
    SERVER_NAME.get_or_init(|| Arc::from("Server")).clone()
}

#[inline]
fn server_display() -> Arc<Text> {
    SERVER_DISPLAY.get_or_init(|| Arc::new(Text::plain("Server"))).clone()
}

impl Source {
    /// `ServerPlayer.createCommandSourceStack`.
    pub fn player(g: &Game, slot: usize) -> Option<Source> {
        let p = g.players.get(slot)?.as_ref()?;
        let level = g.op_level_of(&p.name);
        Some(Source {
            output: Output::Player(p.eid),
            pos: p.pos,
            rot: [p.pitch, p.yaw],
            dim: p.dim.key(),
            level,
            text_name: Arc::from(p.name.as_str()),
            display: Arc::new(player_display_name(g, slot)),
            entity: Some(p.eid),
            silent: false,
            anchor_eyes: false,
            callback: None,
        })
    }

    /// `MinecraftServer.createCommandSourceStack` (console, level 4).
    pub fn console(g: &Game) -> Source {
        Source {
            output: Output::Console,
            pos: [g.spawn[0].floor(), g.spawn[1].floor(), g.spawn[2].floor()],
            rot: [0.0, 0.0],
            dim: OVERWORLD,
            level: 4,
            text_name: server_name(),
            display: server_display(),
            entity: None,
            silent: false,
            anchor_eyes: false,
            callback: None,
        }
    }

    /// `RconConsoleSource.createCommandSourceStack` (level 4, captured output).
    pub fn rcon(g: &Game) -> Source {
        Source {
            output: Output::Rcon,
            pos: [g.spawn[0].floor(), g.spawn[1].floor(), g.spawn[2].floor()],
            rot: [0.0, 0.0],
            dim: OVERWORLD,
            level: 4,
            text_name: Arc::from("Rcon"),
            display: Arc::new(Text::plain("Rcon")),
            entity: None,
            silent: false,
            anchor_eyes: false,
            callback: None,
        }
    }

    /// `getGameLoopSender`: silent level-2 console source for ticks/schedules.
    #[inline]
    pub fn game_loop(g: &Game) -> Source {
        Source {
            output: Output::Console,
            pos: [g.spawn[0].floor(), g.spawn[1].floor(), g.spawn[2].floor()],
            rot: [0.0, 0.0],
            dim: OVERWORLD,
            level: 2,
            text_name: server_name(),
            display: server_display(),
            entity: None,
            silent: true,
            anchor_eyes: false,
            callback: None,
        }
    }

    /// Command block source: centre of the block, level 2.
    pub fn command_block(pos: [i32; 3], name: &str, display: Text) -> Source {
        let text_name = if name == "@" {
            CB_DEFAULT_NAME.get_or_init(|| Arc::from("@")).clone()
        } else {
            Arc::from(name)
        };
        Source {
            output: Output::CommandBlock(pos),
            pos: [pos[0] as f64 + 0.5, pos[1] as f64 + 0.5, pos[2] as f64 + 0.5],
            rot: [0.0, 0.0],
            dim: OVERWORLD,
            level: 2,
            text_name,
            display: Arc::new(display),
            entity: None,
            silent: false,
            anchor_eyes: false,
            callback: None,
        }
    }

    /// Command block minecart source (`MinecartCommandBase.createCommandSourceStack`):
    /// entity position/rotation/dimension, level 2.
    pub fn command_minecart(eid: i32, pos: [f64; 3], rot: [f32; 2], dim: &'static str, name: &str, display: Text) -> Source {
        let text_name = if name == "@" {
            CB_DEFAULT_NAME.get_or_init(|| Arc::from("@")).clone()
        } else {
            Arc::from(name)
        };
        Source {
            output: Output::CommandMinecart(eid),
            pos,
            rot,
            dim,
            level: 2,
            text_name,
            display: Arc::new(display),
            entity: Some(eid),
            silent: false,
            anchor_eyes: false,
            callback: None,
        }
    }

    pub fn with_pos(&self, pos: [f64; 3]) -> Source {
        Source { pos, ..self.clone() }
    }
    pub fn with_rot(&self, rot: [f32; 2]) -> Source {
        Source { rot, ..self.clone() }
    }
    pub fn with_level(&self, level: u8) -> Source {
        Source { level, ..self.clone() }
    }
    pub fn with_max_level(&self, level: u8) -> Source {
        Source { level: self.level.min(level), ..self.clone() }
    }
    pub fn with_silent(&self) -> Source {
        Source { silent: true, ..self.clone() }
    }
    pub fn with_anchor(&self, eyes: bool) -> Source {
        Source { anchor_eyes: eyes, ..self.clone() }
    }
    pub fn with_callback(&self, cb: Callback) -> Source {
        Source { callback: cb, ..self.clone() }
    }
    pub fn with_dim(&self, dim: &'static str) -> Source {
        Source { dim, ..self.clone() }
    }
    #[inline]
    pub fn dim_id(&self) -> rine_world::DimensionId {
        rine_world::DimensionId::from_key(self.dim).unwrap_or(rine_world::DimensionId::Overworld)
    }
    /// `withEntity`: name and display name follow the entity.
    pub fn with_entity(&self, g: &Game, eid: i32) -> Source {
        let (name, display) = entity_names(g, eid);
        Source { entity: Some(eid), text_name: Arc::from(name.as_str()), display: Arc::new(display), ..self.clone() }
    }
}

fn uuid_ints(u: uuid::Uuid) -> [i32; 4] {
    let b = u.as_u128();
    [(b >> 96) as i32, (b >> 64) as i32, (b >> 32) as i32, b as i32]
}

/// `Player.getDisplayName()`: team-formatted name with `/tell` click,
/// entity hover and name insertion.
pub fn player_display_name(g: &Game, slot: usize) -> Text {
    let Some(p) = g.players.get(slot).and_then(|p| p.as_ref()) else { return Text::plain("") };
    let name = Text::plain(p.name.clone());
    let base = super::team_format(g, &p.name, name.clone());
    base.on_click(click_suggest(format!("/tell {} ", p.name)))
        .on_hover(hover_entity("minecraft:player", uuid_ints(p.uuid), Some(&name)))
        .insertion(p.name.clone())
}

/// `Entity.getName()` for non-player entities.
pub fn entity_plain_name(g: &Game, eid: i32) -> Text {
    if let Some(n) = g.ent_meta.get(&eid).and_then(|m| m.custom_name.clone()) {
        return n;
    }
    let Some(e) = g.entities.get(eid) else { return Text::plain("") };
    match &e.kind {
        Kind::Item { stack, .. } => {
            let items = &rine_data::get().items;
            let name = items.get(stack.item).map(|i| i.name.as_str()).unwrap_or("air");
            Text::key(item_description_id(name))
        }
        Kind::Falling { state } => {
            let block = &rine_data::get().blocks.block_of(*state).name;
            let block = block.strip_prefix("minecraft:").unwrap_or(block);
            Text::tr("entity.minecraft.falling_block_type", vec![Text::key(format!("block.minecraft.{block}"))])
        }
        Kind::Mob(m) if crate::game::entity_data::type_key(e.ty) == "minecraft:villager" => {
            let key = m
                .merchant
                .as_ref()
                .map_or("entity.minecraft.villager.none", |mr| crate::trading::profession_display_key(mr.data.prof));
            Text::key(key)
        }
        _ => Text::key(crate::game::entity_data::name_key(e.ty)),
    }
}

/// `item.minecraft.x` or `block.minecraft.x` for an item id (`x`).
pub fn item_description_id(item: &str) -> String {
    let name = item.strip_prefix("minecraft:").unwrap_or(item);
    if rine_data::get().blocks.block(name).is_some() {
        format!("block.minecraft.{name}")
    } else {
        format!("item.minecraft.{name}")
    }
}

/// Entity type id (`minecraft:item`) of an entity id.
pub fn entity_type_id(g: &Game, eid: i32) -> &'static str {
    if g.by_eid.contains_key(&eid) {
        return "minecraft:player";
    }
    g.entities.get(eid).map_or("minecraft:marker", |e| crate::game::entity_data::type_key(e.ty))
}

/// (`getScoreboardName`-like text name, `getDisplayName()`).
pub fn entity_names(g: &Game, eid: i32) -> (String, Text) {
    if let Some(&slot) = g.by_eid.get(&eid) {
        let name = g.players[slot].as_ref().map(|p| p.name.clone()).unwrap_or_default();
        return (name, player_display_name(g, slot));
    }
    let Some(e) = g.entities.get(eid) else { return (String::new(), Text::plain("")) };
    let plain = entity_plain_name(g, eid);
    let uuid = e.uuid;
    let text_name = plain.plain_string_resolved();
    let ty = entity_type_id(g, eid);
    let disp = super::team_format(g, &uuid.to_string(), plain.clone())
        .on_hover(hover_entity(ty, uuid_ints(uuid), Some(&plain)))
        .insertion(uuid.to_string());
    (text_name, disp)
}

/// Display name of any entity id.
pub fn display_name(g: &Game, eid: i32) -> Text {
    entity_names(g, eid).1
}

trait PlainResolved {
    fn plain_string_resolved(&self) -> String;
}
impl PlainResolved for Text {
    fn plain_string_resolved(&self) -> String {
        match &self.content {
            Content::Translate { key, .. } => {
                let last = key.rsplit('.').next().unwrap_or(key);
                let mut s = String::new();
                for (i, w) in last.split('_').enumerate() {
                    if i > 0 {
                        s.push(' ');
                    }
                    let mut c = w.chars();
                    if let Some(f) = c.next() {
                        s.extend(f.to_uppercase());
                        s.push_str(c.as_str());
                    }
                }
                s
            }
            _ => self.plain_string(),
        }
    }
}

/// Decode an NBT text component (string, list, or compound).
pub fn text_from_tag(t: &Tag) -> Text {
    match t {
        Tag::String(s) => Text::plain(s.clone()),
        Tag::Compound(f) if f.len() == 1 && f[0].0.is_empty() => text_from_tag(&f[0].1),
        Tag::List(items) => {
            let mut it = items.iter();
            let Some(first) = it.next() else { return Text::empty() };
            let mut base = text_from_tag(first);
            for e in it {
                base.extra.push(text_from_tag(e));
            }
            base
        }
        Tag::Compound(_) => {
            let gs = |k: &str| match t.get(k) {
                Some(Tag::String(s)) => Some(s.clone()),
                _ => None,
            };
            let gb = |k: &str| match t.get(k) {
                Some(Tag::Byte(b)) => Some(*b != 0),
                _ => None,
            };
            let mut out = Text::empty();
            if let Some(s) = gs("text") {
                out.text = s;
            } else if let Some(k) = gs("translate") {
                let with = match t.get("with") {
                    Some(Tag::List(l)) => l.iter().map(text_from_tag).collect(),
                    _ => Vec::new(),
                };
                out.content = Content::Translate { key: k.into(), fallback: gs("fallback"), with };
            } else if let Some(k) = gs("keybind") {
                out.content = Content::Keybind(k);
            } else {
                const STYLE: &[&str] = &[
                    "color", "bold", "italic", "underlined", "strikethrough", "obfuscated", "font", "insertion", "shadow_color",
                    "click_event", "hover_event", "extra", "type",
                ];
                if let Tag::Compound(fields) = t {
                    let raw: Vec<(String, Tag)> = fields.iter().filter(|(k, _)| !STYLE.contains(&k.as_str())).cloned().collect();
                    if !raw.is_empty() {
                        out.content = Content::Raw(raw);
                    }
                }
            }
            out.color = gs("color").map(Into::into);
            out.bold = gb("bold");
            out.italic = gb("italic");
            out.underlined = gb("underlined");
            out.strikethrough = gb("strikethrough");
            out.obfuscated = gb("obfuscated");
            out.font = gs("font");
            out.insertion = gs("insertion");
            out.shadow_color = match t.get("shadow_color") {
                Some(Tag::Int(v)) => Some(*v),
                Some(Tag::List(items)) if items.len() == 4 => {
                    let ch = |idx: usize| -> Option<u32> {
                        let f = match &items[idx] {
                            Tag::Float(v) => f64::from(*v),
                            Tag::Double(v) => *v,
                            Tag::Int(v) => f64::from(*v),
                            Tag::Byte(v) => f64::from(*v),
                            _ => return None,
                        };
                        Some((f.clamp(0.0, 1.0) * 255.0).floor() as u32 & 0xFF)
                    };
                    if let (Some(r), Some(g), Some(b), Some(a)) = (ch(0), ch(1), ch(2), ch(3)) {
                        Some(((a << 24) | (r << 16) | (g << 8) | b) as i32)
                    } else {
                        None
                    }
                }
                _ => None,
            };
            out.click = t.get("click_event").cloned().map(Box::new);
            out.hover = t.get("hover_event").cloned().map(Box::new);
            if let Some(Tag::List(l)) = t.get("extra") {
                out.extra = l.iter().map(text_from_tag).collect();
            }
            out
        }
        Tag::Byte(v) => Text::plain(v.to_string()),
        Tag::Short(v) => Text::plain(v.to_string()),
        Tag::Int(v) => Text::plain(v.to_string()),
        Tag::Long(v) => Text::plain(v.to_string()),
        Tag::Float(v) => Text::plain(rine_command::error::java_float(*v)),
        Tag::Double(v) => Text::plain(rine_command::error::java_double(*v)),
        _ => Text::empty(),
    }
}
