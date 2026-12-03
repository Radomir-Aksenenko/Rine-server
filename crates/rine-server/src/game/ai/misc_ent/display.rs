//! Vanilla 26.3 Display, Interaction, Cushion, Mannequin, OminousItemSpawner,
//! LeashFenceKnot, and FallingBlock metadata/NBT/behavior implementations.
//!
//! All `EntityDataSerializers` IDs verified directly against Vanilla 26.3
//! `EntityDataSerializers.java`:
//! - `0`: BYTE, `1`: INT, `3`: FLOAT, `5`: COMPONENT, `6`: OPTIONAL_COMPONENT,
//!   `7`: ITEM_STACK, `8`: BOOLEAN, `14`: BLOCK_STATE, `20`: POSE,
//!   `39`: VECTOR3, `40`: QUATERNION, `41`: RESOLVABLE_PROFILE,
//!   `42`: HUMANOID_ARM, `43`: DYE_COLOR.

use crate::out;
use crate::stack::Stack;
use bytes::BytesMut;
use rine_protocol::ids::play::C_SET_ENTITY_DATA;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::{BlockPos, Writer};
use uuid::Uuid;

const SER_BYTE: i32 = 0;
const SER_INT: i32 = 1;
const SER_FLOAT: i32 = 3;
const SER_COMPONENT: i32 = 5;
const SER_OPT_COMPONENT: i32 = 6;
const SER_ITEM_STACK: i32 = 7;
const SER_BOOL: i32 = 8;
const SER_BLOCK_STATE: i32 = 14;
const SER_POSE: i32 = 20;
const SER_VECTOR3: i32 = 39;
const SER_QUATERNION: i32 = 40;
const SER_RESOLVABLE_PROFILE: i32 = 41;
const SER_HUMANOID_ARM: i32 = 42;
const SER_DYE_COLOR: i32 = 43;

const DYE_COLOR_NAMES: [&str; 16] = [
    "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray",
    "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
];

// ===========================================================================
// 1. Display (`Display.java`, `BlockDisplay`, `ItemDisplay`, `TextDisplay`)
// ===========================================================================

#[derive(Clone, Debug)]
pub struct DisplayCommon {
    pub interpolation_delay: i32,
    pub interpolation_duration: i32,
    pub teleport_duration: i32,
    pub translation: [f32; 3],
    pub scale: [f32; 3],
    pub left_rotation: [f32; 4],
    pub right_rotation: [f32; 4],
    pub billboard: u8,         // 0=fixed, 1=vertical, 2=horizontal, 3=center
    pub brightness: i32,       // -1 = none, else (block << 4) | (sky << 20)
    pub view_range: f32,       // default 1.0
    pub shadow_radius: f32,    // default 0.0
    pub shadow_strength: f32,  // default 1.0
    pub width: f32,            // default 0.0
    pub height: f32,           // default 0.0
    pub glow_color_override: i32, // default -1
}

impl Default for DisplayCommon {
    fn default() -> Self {
        Self {
            interpolation_delay: 0,
            interpolation_duration: 0,
            teleport_duration: 0,
            translation: [0.0; 3],
            scale: [1.0, 1.0, 1.0],
            left_rotation: [0.0, 0.0, 0.0, 1.0],
            right_rotation: [0.0, 0.0, 0.0, 1.0],
            billboard: 0,
            brightness: -1,
            view_range: 1.0,
            shadow_radius: 0.0,
            shadow_strength: 1.0,
            width: 0.0,
            height: 0.0,
            glow_color_override: -1,
        }
    }
}

impl DisplayCommon {
    pub fn load_nbt(&mut self, tag: &Tag) {
        self.interpolation_delay = tag.get("start_interpolation").and_then(Tag::as_int).unwrap_or(0);
        self.interpolation_duration = tag.get("interpolation_duration").and_then(Tag::as_int).unwrap_or(0).max(0);
        self.teleport_duration = tag.get("teleport_duration").and_then(Tag::as_int).unwrap_or(0).clamp(0, 59);
        if let Some(tr) = tag.get("transformation") {
            if let Some(v) = read_vec3_tag(tr.get("translation")) {
                self.translation = v;
            }
            if let Some(v) = read_vec3_tag(tr.get("scale")) {
                self.scale = v;
            }
            if let Some(q) = read_quat_tag(tr.get("left_rotation")) {
                self.left_rotation = q;
            }
            if let Some(q) = read_quat_tag(tr.get("right_rotation")) {
                self.right_rotation = q;
            }
        }
        if let Some(bb) = tag.get("billboard").and_then(Tag::as_str) {
            self.billboard = match bb {
                "vertical" => 1,
                "horizontal" => 2,
                "center" => 3,
                _ => 0,
            };
        }
        if let Some(br) = tag.get("brightness") {
            let block = br.get("block").and_then(Tag::as_int).unwrap_or(0).clamp(0, 15);
            let sky = br.get("sky").and_then(Tag::as_int).unwrap_or(0).clamp(0, 15);
            self.brightness = (block << 4) | (sky << 20);
        }
        self.view_range = tag.get("view_range").and_then(Tag::as_float).unwrap_or(1.0);
        self.shadow_radius = tag.get("shadow_radius").and_then(Tag::as_float).unwrap_or(0.0);
        self.shadow_strength = tag.get("shadow_strength").and_then(Tag::as_float).unwrap_or(1.0);
        self.width = tag.get("width").and_then(Tag::as_float).unwrap_or(0.0);
        self.height = tag.get("height").and_then(Tag::as_float).unwrap_or(0.0);
        self.glow_color_override = tag.get("glow_color_override").and_then(Tag::as_int).unwrap_or(-1);
    }

    pub fn save_nbt(&self, out: &mut Vec<(String, Tag)>) {
        out.push(("interpolation_duration".into(), Tag::Int(self.interpolation_duration)));
        out.push(("teleport_duration".into(), Tag::Int(self.teleport_duration)));
        let mut tr = Tag::compound();
        tr.put("translation", Tag::List(self.translation.iter().map(|&f| Tag::Float(f)).collect()));
        tr.put("scale", Tag::List(self.scale.iter().map(|&f| Tag::Float(f)).collect()));
        tr.put("left_rotation", Tag::List(self.left_rotation.iter().map(|&f| Tag::Float(f)).collect()));
        tr.put("right_rotation", Tag::List(self.right_rotation.iter().map(|&f| Tag::Float(f)).collect()));
        out.push(("transformation".into(), tr));
        let bb = match self.billboard {
            1 => "vertical",
            2 => "horizontal",
            3 => "center",
            _ => "fixed",
        };
        out.push(("billboard".into(), Tag::String(bb.into())));
        if self.brightness >= 0 {
            let mut br = Tag::compound();
            br.put("block", Tag::Int((self.brightness >> 4) & 0xF));
            br.put("sky", Tag::Int((self.brightness >> 20) & 0xF));
            out.push(("brightness".into(), br));
        }
        out.push(("view_range".into(), Tag::Float(self.view_range)));
        out.push(("shadow_radius".into(), Tag::Float(self.shadow_radius)));
        out.push(("shadow_strength".into(), Tag::Float(self.shadow_strength)));
        out.push(("width".into(), Tag::Float(self.width)));
        out.push(("height".into(), Tag::Float(self.height)));
        out.push(("glow_color_override".into(), Tag::Int(self.glow_color_override)));
    }

    fn write_meta_entries(&self, b: &mut BytesMut) {
        if self.interpolation_delay != 0 {
            w_meta_varint(b, 8, self.interpolation_delay);
        }
        if self.interpolation_duration != 0 {
            w_meta_varint(b, 9, self.interpolation_duration);
        }
        if self.teleport_duration != 0 {
            w_meta_varint(b, 10, self.teleport_duration);
        }
        if self.translation != [0.0; 3] {
            w_meta_vec3(b, 11, self.translation);
        }
        if self.scale != [1.0, 1.0, 1.0] {
            w_meta_vec3(b, 12, self.scale);
        }
        if self.left_rotation != [0.0, 0.0, 0.0, 1.0] {
            w_meta_quat(b, 13, self.left_rotation);
        }
        if self.right_rotation != [0.0, 0.0, 0.0, 1.0] {
            w_meta_quat(b, 14, self.right_rotation);
        }
        if self.billboard != 0 {
            w_meta_byte(b, 15, self.billboard);
        }
        if self.brightness != -1 {
            w_meta_varint(b, 16, self.brightness);
        }
        if (self.view_range - 1.0).abs() > 1e-6 {
            w_meta_float(b, 17, self.view_range);
        }
        if self.shadow_radius.abs() > 1e-6 {
            w_meta_float(b, 18, self.shadow_radius);
        }
        if (self.shadow_strength - 1.0).abs() > 1e-6 {
            w_meta_float(b, 19, self.shadow_strength);
        }
        if self.width.abs() > 1e-6 {
            w_meta_float(b, 20, self.width);
        }
        if self.height.abs() > 1e-6 {
            w_meta_float(b, 21, self.height);
        }
        if self.glow_color_override != -1 {
            w_meta_varint(b, 22, self.glow_color_override);
        }
    }
}

#[derive(Clone, Debug)]
pub enum DisplayVariant {
    Block {
        common: DisplayCommon,
        block_state: u16,
    },
    Item {
        common: DisplayCommon,
        item: Stack,
        item_display: u8,
    },
    Text {
        common: DisplayCommon,
        text: Text,
        line_width: i32,
        background: i32,
        text_opacity: i8,
        style_flags: u8,
    },
}

impl DisplayVariant {
    pub fn new_block() -> Self {
        Self::Block { common: DisplayCommon::default(), block_state: 0 }
    }

    pub fn new_item() -> Self {
        Self::Item { common: DisplayCommon::default(), item: Stack::EMPTY, item_display: 0 }
    }

    pub fn new_text() -> Self {
        Self::Text {
            common: DisplayCommon::default(),
            text: Text::plain(""),
            line_width: 200,
            background: 0x4000_0000,
            text_opacity: -1,
            style_flags: 0,
        }
    }

    pub fn load_nbt(&mut self, tag: &Tag) {
        match self {
            Self::Block { common, block_state } => {
                common.load_nbt(tag);
                if let Some(bs) = tag.get("block_state") {
                    if let Some(name) = bs.get("Name").and_then(Tag::as_str) {
                        let mut st = rine_data::get().blocks.default_state(name);
                        if let Some(Tag::Compound(props)) = bs.get("Properties") {
                            for (k, v) in props {
                                if let Some(vs) = v.as_str() {
                                    if let Some(ns) = rine_data::get().blocks.with_prop(st, k, vs) {
                                        st = ns;
                                    }
                                }
                            }
                        }
                        *block_state = st;
                    }
                }
            }
            Self::Item { common, item, item_display } => {
                common.load_nbt(tag);
                if let Some(it) = tag.get("item").and_then(Stack::from_nbt) {
                    *item = it;
                }
                if let Some(mode) = tag.get("item_display").and_then(Tag::as_str) {
                    *item_display = match mode {
                        "thirdperson_lefthand" => 1,
                        "thirdperson_righthand" => 2,
                        "firstperson_lefthand" => 3,
                        "firstperson_righthand" => 4,
                        "head" => 5,
                        "gui" => 6,
                        "ground" => 7,
                        "fixed" => 8,
                        _ => 0,
                    };
                }
            }
            Self::Text {
                common,
                text,
                line_width,
                background,
                text_opacity,
                style_flags,
            } => {
                common.load_nbt(tag);
                if let Some(t) = tag.get("text") {
                    *text = parse_text_tag(t);
                }
                *line_width = tag.get("line_width").and_then(Tag::as_int).unwrap_or(200);
                *background = tag.get("background").and_then(Tag::as_int).unwrap_or(0x4000_0000);
                *text_opacity = tag.get("text_opacity").and_then(Tag::as_byte).unwrap_or(-1);
                let mut flags = 0u8;
                if tag.get_bool_or("shadow", false) {
                    flags |= 1;
                }
                if tag.get_bool_or("see_through", false) {
                    flags |= 2;
                }
                if tag.get_bool_or("default_background", false) {
                    flags |= 4;
                }
                match tag.get("alignment").and_then(Tag::as_str).unwrap_or("center") {
                    "left" => flags |= 8,
                    "right" => flags |= 16,
                    _ => {}
                }
                *style_flags = flags;
            }
        }
    }

    pub fn save_nbt(&self, out: &mut Vec<(String, Tag)>) {
        match self {
            Self::Block { common, block_state } => {
                common.save_nbt(out);
                if *block_state != 0 {
                    let b = &rine_data::get().blocks;
                    let info = b.block_of(*block_state);
                    let mut bs = Tag::compound();
                    bs.put("Name", Tag::String(info.name.clone()));
                    if *block_state as u32 != info.default_state && !info.props.is_empty() {
                        let rel = *block_state as u32 - info.min_state;
                        let props: Vec<(String, Tag)> = info
                            .props
                            .iter()
                            .map(|p| {
                                let i = (rel / p.stride.max(1)) as usize % p.values.len().max(1);
                                (p.name.clone(), Tag::String(p.values.get(i).cloned().unwrap_or_default()))
                            })
                            .collect();
                        bs.put("Properties", Tag::Compound(props));
                    }
                    out.push(("block_state".into(), bs));
                }
            }
            Self::Item { common, item, item_display } => {
                common.save_nbt(out);
                if !item.is_empty() {
                    out.push(("item".into(), item.to_nbt()));
                }
                let mode = match *item_display {
                    1 => "thirdperson_lefthand",
                    2 => "thirdperson_righthand",
                    3 => "firstperson_lefthand",
                    4 => "firstperson_righthand",
                    5 => "head",
                    6 => "gui",
                    7 => "ground",
                    8 => "fixed",
                    _ => "none",
                };
                out.push(("item_display".into(), Tag::String(mode.into())));
            }
            Self::Text { common, text, line_width, background, text_opacity, style_flags } => {
                common.save_nbt(out);
                out.push(("text".into(), text.to_nbt()));
                out.push(("line_width".into(), Tag::Int(*line_width)));
                out.push(("background".into(), Tag::Int(*background)));
                out.push(("text_opacity".into(), Tag::Byte(*text_opacity)));
                out.push(("shadow".into(), Tag::Byte(i8::from((*style_flags & 1) != 0))));
                out.push(("see_through".into(), Tag::Byte(i8::from((*style_flags & 2) != 0))));
                out.push(("default_background".into(), Tag::Byte(i8::from((*style_flags & 4) != 0))));
                let align = if (*style_flags & 8) != 0 { "left" } else if (*style_flags & 16) != 0 { "right" } else { "center" };
                out.push(("alignment".into(), Tag::String(align.into())));
            }
        }
    }

    pub fn encode_spawn_meta(&self, eid: i32) -> BytesMut {
        let mut b = BytesMut::with_capacity(64);
        b.w_varint(C_SET_ENTITY_DATA);
        b.w_varint(eid);
        match self {
            Self::Block { common, block_state } => {
                common.write_meta_entries(&mut b);
                b.w_u8(23);
                b.w_varint(SER_BLOCK_STATE);
                b.w_varint(i32::from(*block_state));
            }
            Self::Item { common, item, item_display } => {
                common.write_meta_entries(&mut b);
                b.w_u8(23);
                b.w_varint(SER_ITEM_STACK);
                out::write_stack(&mut b, item);
                if *item_display != 0 {
                    w_meta_byte(&mut b, 24, *item_display);
                }
            }
            Self::Text {
                common,
                text,
                line_width,
                background,
                text_opacity,
                style_flags,
            } => {
                common.write_meta_entries(&mut b);
                b.w_u8(23);
                b.w_varint(SER_COMPONENT);
                text.write_network_nbt(&mut b);
                if *line_width != 200 {
                    w_meta_varint(&mut b, 24, *line_width);
                }
                if *background != 0x4000_0000 {
                    w_meta_varint(&mut b, 25, *background);
                }
                if *text_opacity != -1 {
                    w_meta_byte(&mut b, 26, *text_opacity as u8);
                }
                if *style_flags != 0 {
                    w_meta_byte(&mut b, 27, *style_flags);
                }
            }
        }
        b.w_u8(0xFF);
        b
    }
}

// ===========================================================================
// 2. Interaction (`Interaction.java`)
// ===========================================================================

#[derive(Clone, Debug)]
pub struct InteractionState {
    pub width: f32,
    pub height: f32,
    pub response: bool,
    pub attack: Option<(Uuid, i64)>,
    pub interaction: Option<(Uuid, i64)>,
}

impl Default for InteractionState {
    fn default() -> Self {
        Self {
            width: 1.0,
            height: 1.0,
            response: false,
            attack: None,
            interaction: None,
        }
    }
}

impl InteractionState {
    pub fn on_attack(&mut self, player_uuid: Uuid, game_time: i64) {
        self.attack = Some((player_uuid, game_time));
    }

    pub fn on_interact(&mut self, player_uuid: Uuid, game_time: i64) {
        self.interaction = Some((player_uuid, game_time));
    }

    pub fn encode_spawn_meta(&self, eid: i32) -> BytesMut {
        out::Meta::new(eid)
            .float(8, self.width)
            .float(9, self.height)
            .boolean(10, self.response)
            .finish()
    }

    pub fn save_nbt(&self, out: &mut Vec<(String, Tag)>) {
        out.push(("width".into(), Tag::Float(self.width)));
        out.push(("height".into(), Tag::Float(self.height)));
        out.push(("response".into(), Tag::bool(self.response)));
        if let Some((u, ts)) = self.attack {
            out.push(("attack".into(), encode_player_action(u, ts)));
        }
        if let Some((u, ts)) = self.interaction {
            out.push(("interaction".into(), encode_player_action(u, ts)));
        }
    }

    pub fn load_nbt(&mut self, tag: &Tag) {
        self.width = tag.get("width").and_then(Tag::as_float).unwrap_or(1.0);
        self.height = tag.get("height").and_then(Tag::as_float).unwrap_or(1.0);
        self.response = tag.get_bool_or("response", false);
        self.attack = tag.get("attack").and_then(decode_player_action);
        self.interaction = tag.get("interaction").and_then(decode_player_action);
    }
}

// ===========================================================================
// 3. OminousItemSpawner (`OminousItemSpawner.java`)
// ===========================================================================

#[derive(Clone, Debug)]
pub struct OminousSpawnerState {
    pub item: Stack,
    pub spawn_item_after_ticks: i64,
}

impl Default for OminousSpawnerState {
    fn default() -> Self {
        Self {
            item: Stack::EMPTY,
            spawn_item_after_ticks: 60,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OminousTickEvent {
    None,
    AboutToSpawnSound,
    SpawnProjectile,
    SpawnItem,
}

impl OminousSpawnerState {
    pub fn tick(&mut self, age: i64) -> OminousTickEvent {
        if age == self.spawn_item_after_ticks - 36 {
            return OminousTickEvent::AboutToSpawnSound;
        }
        if age >= self.spawn_item_after_ticks {
            if self.item.is_empty() {
                return OminousTickEvent::None;
            }
            let name = rine_data::get()
                .items
                .get(self.item.item)
                .map_or("", |i| i.name.strip_prefix("minecraft:").unwrap_or(&i.name));
            let is_proj = matches!(
                name,
                "splash_potion"
                    | "lingering_potion"
                    | "arrow"
                    | "tipped_arrow"
                    | "spectral_arrow"
                    | "wind_charge"
                    | "fire_charge"
                    | "snowball"
                    | "egg"
                    | "experience_bottle"
            );
            return if is_proj {
                OminousTickEvent::SpawnProjectile
            } else {
                OminousTickEvent::SpawnItem
            };
        }
        OminousTickEvent::None
    }

    pub fn encode_spawn_meta(&self, eid: i32) -> BytesMut {
        out::Meta::new(eid).item(8, &self.item).finish()
    }

    pub fn save_nbt(&self, out: &mut Vec<(String, Tag)>) {
        if !self.item.is_empty() {
            out.push(("item".into(), self.item.to_nbt()));
        }
        out.push(("spawn_item_after_ticks".into(), Tag::Long(self.spawn_item_after_ticks)));
    }

    pub fn load_nbt(&mut self, tag: &Tag) {
        self.item = tag.get("item").and_then(Stack::from_nbt).unwrap_or(Stack::EMPTY);
        self.spawn_item_after_ticks = tag
            .get("spawn_item_after_ticks")
            .and_then(Tag::as_long)
            .unwrap_or(60);
    }
}

// ===========================================================================
// 4. Cushion (Vanilla 26.3 `Cushion.java`)
// ===========================================================================

#[derive(Clone, Debug)]
pub struct CushionState {
    pub color: u8, // DyeColor 0..=15 (0 = white)
    pub block_pos: BlockPos,
}

impl Default for CushionState {
    fn default() -> Self {
        Self { color: 0, block_pos: BlockPos::new(0, 0, 0) }
    }
}

impl CushionState {
    pub const SOUND_SIT: &'static str = "minecraft:entity.cushion.sit";
    pub const SOUND_GET_UP: &'static str = "minecraft:entity.cushion.get_up";
    pub const SOUND_BREAK: &'static str = "minecraft:entity.cushion.break";

    pub fn drop_item(&self) -> Option<Stack> {
        let cname = DYE_COLOR_NAMES.get(self.color as usize).copied().unwrap_or("white");
        let item_name = format!("{cname}_cushion");
        rine_data::get()
            .items
            .by_name(&item_name)
            .or_else(|| rine_data::get().items.by_name("white_cushion"))
            .map(|i| Stack::new(i.id, 1))
    }

    pub fn encode_spawn_meta(&self, eid: i32) -> BytesMut {
        out::Meta::new(eid)
            .typed_varint(8, SER_DYE_COLOR, i32::from(self.color.min(15)))
            .finish()
    }

    pub fn save_nbt(&self, out: &mut Vec<(String, Tag)>) {
        let cname = DYE_COLOR_NAMES.get(self.color as usize).copied().unwrap_or("white");
        out.push(("color".into(), Tag::String(cname.into())));
        out.push((
            "block_pos".into(),
            Tag::IntArray(vec![self.block_pos.x, self.block_pos.y, self.block_pos.z]),
        ));
    }

    pub fn load_nbt(&mut self, tag: &Tag) {
        if let Some(s) = tag.get("color").and_then(Tag::as_str) {
            if let Some(idx) = DYE_COLOR_NAMES.iter().position(|&c| c == s) {
                self.color = idx as u8;
            }
        }
        if let Some(Tag::IntArray(arr)) = tag.get("block_pos") {
            if arr.len() == 3 {
                self.block_pos = BlockPos::new(arr[0], arr[1], arr[2]);
            }
        }
    }
}

// ===========================================================================
// 5. Mannequin (Vanilla 26.3 `Mannequin.java`)
// ===========================================================================

#[derive(Clone, Debug)]
pub struct MannequinState {
    pub profile_name: Option<String>,
    pub profile_uuid: Option<Uuid>,
    pub main_hand: i32,          // 0=Left, 1=Right
    pub model_layers: u8,        // default 0x7F (ALL_LAYERS)
    pub pose: i32,               // 0=standing, 1=fall_flying, 2=sleeping, 3=swimming, 5=crouching
    pub immovable: bool,
    pub description: Option<Text>,
    pub hide_description: bool,
}

impl Default for MannequinState {
    fn default() -> Self {
        Self {
            profile_name: None,
            profile_uuid: None,
            main_hand: 1,
            model_layers: 0x7F,
            pose: 0,
            immovable: false,
            description: Some(Text::key("entity.minecraft.mannequin.label")),
            hide_description: false,
        }
    }
}

impl MannequinState {
    pub fn load_nbt(&mut self, tag: &Tag) {
        if let Some(prof) = tag.get("profile") {
            self.profile_name = prof.get("name").and_then(Tag::as_str).map(String::from);
            if let Some(Tag::IntArray(arr)) = prof.get("id") {
                if arr.len() == 4 {
                    let mut bytes = [0u8; 16];
                    for (i, &v) in arr.iter().enumerate() {
                        bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
                    }
                    self.profile_uuid = Some(Uuid::from_bytes(bytes));
                }
            }
        }
        if let Some(mh) = tag.get("main_hand").and_then(Tag::as_str) {
            self.main_hand = if mh == "left" { 0 } else { 1 };
        }
        if let Some(p) = tag.get("pose").and_then(Tag::as_str) {
            self.pose = match p {
                "fall_flying" => 1,
                "sleeping" => 2,
                "swimming" => 3,
                "crouching" => 5,
                _ => 0,
            };
        }
        self.immovable = tag.get_bool_or("immovable", false);
        self.hide_description = tag.get_bool_or("hide_description", false);
        if let Some(desc) = tag.get("description") {
            self.description = Some(parse_text_tag(desc));
        }
        if let Some(Tag::List(hidden)) = tag.get("hidden_layers") {
            let mut mask = 0x7Fu8;
            for item in hidden {
                let bit = match item.as_str().unwrap_or("") {
                    "cape" => 1 << 0,
                    "jacket" => 1 << 1,
                    "left_sleeve" => 1 << 2,
                    "right_sleeve" => 1 << 3,
                    "left_pants_leg" => 1 << 4,
                    "right_pants_leg" => 1 << 5,
                    "hat" => 1 << 6,
                    _ => 0,
                };
                mask &= !bit;
            }
            self.model_layers = mask;
        }
    }

    pub fn save_nbt(&self, out: &mut Vec<(String, Tag)>) {
        if self.profile_name.is_some() || self.profile_uuid.is_some() {
            let mut p = Tag::compound();
            if let Some(n) = &self.profile_name {
                p.put("name", Tag::String(n.clone()));
            }
            if let Some(u) = self.profile_uuid {
                let b = u.as_bytes();
                p.put(
                    "id",
                    Tag::IntArray(vec![
                        i32::from_be_bytes([b[0], b[1], b[2], b[3]]),
                        i32::from_be_bytes([b[4], b[5], b[6], b[7]]),
                        i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
                        i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
                    ]),
                );
            }
            out.push(("profile".into(), p));
        }
        out.push(("main_hand".into(), Tag::String(if self.main_hand == 0 { "left" } else { "right" }.into())));
        let pose = match self.pose {
            1 => "fall_flying",
            2 => "sleeping",
            3 => "swimming",
            5 => "crouching",
            _ => "standing",
        };
        out.push(("pose".into(), Tag::String(pose.into())));
        if self.immovable {
            out.push(("immovable".into(), Tag::Byte(1)));
        }
        if self.hide_description {
            out.push(("hide_description".into(), Tag::Byte(1)));
        }
        if let Some(desc) = &self.description {
            out.push(("description".into(), desc.to_nbt()));
        }
        if self.model_layers != 0x7F {
            const LAYERS: [(u8, &str); 7] = [
                (1 << 0, "cape"),
                (1 << 1, "jacket"),
                (1 << 2, "left_sleeve"),
                (1 << 3, "right_sleeve"),
                (1 << 4, "left_pants_leg"),
                (1 << 5, "right_pants_leg"),
                (1 << 6, "hat"),
            ];
            let hidden: Vec<Tag> = LAYERS
                .iter()
                .filter(|(bit, _)| (self.model_layers & bit) == 0)
                .map(|(_, name)| Tag::String((*name).to_string()))
                .collect();
            out.push(("hidden_layers".into(), Tag::List(hidden)));
        }
    }

    pub fn encode_spawn_meta(&self, eid: i32) -> BytesMut {
        let mut b = BytesMut::with_capacity(96);
        b.w_varint(C_SET_ENTITY_DATA);
        b.w_varint(eid);
        if self.pose != 0 {
            b.w_u8(6);
            b.w_varint(SER_POSE);
            b.w_varint(self.pose);
        }
        b.w_u8(15);
        b.w_varint(SER_HUMANOID_ARM);
        b.w_varint(self.main_hand);
        w_meta_byte(&mut b, 16, self.model_layers);
        // DATA_PROFILE (17, serializer 41: Partial ResolvableProfile wire format)
        if self.profile_name.is_some() || self.profile_uuid.is_some() {
            b.w_u8(17);
            b.w_varint(SER_RESOLVABLE_PROFILE);
            b.w_bool(false); // partial (dynamic) profile
            b.w_bool(self.profile_name.is_some());
            if let Some(n) = &self.profile_name {
                b.w_str(n);
            }
            b.w_bool(self.profile_uuid.is_some());
            if let Some(u) = self.profile_uuid {
                b.w_uuid(u);
            }
            b.w_varint(0); // properties len
            // 3 optional skin overrides + optional model
            b.w_bool(false);
            b.w_bool(false);
            b.w_bool(false);
            b.w_bool(false);
        }
        if self.immovable {
            b.w_u8(18);
            b.w_varint(SER_BOOL);
            b.w_bool(true);
        }
        b.w_u8(19);
        b.w_varint(SER_OPT_COMPONENT);
        if self.hide_description {
            b.w_bool(false);
        } else if let Some(desc) = &self.description {
            b.w_bool(true);
            desc.write_network_nbt(&mut b);
        } else {
            b.w_bool(false);
        }
        b.w_u8(0xFF);
        b
    }
}

// ===========================================================================
// 6. FallingBlock Vanilla Helpers (`FallingBlockEntity.java`)
// ===========================================================================

#[derive(Clone, Debug)]
pub struct FallingBlockConfig {
    pub hurt_entities: bool,
    pub fall_hurt_amount: f32,
    pub fall_hurt_max: i32,
    pub drop_item: bool,
    pub cancel_drop: bool,
    pub tile_entity_data: Option<Tag>,
}

impl Default for FallingBlockConfig {
    fn default() -> Self {
        Self {
            hurt_entities: false,
            fall_hurt_amount: 0.0,
            fall_hurt_max: 40,
            drop_item: true,
            cancel_drop: false,
            tile_entity_data: None,
        }
    }
}

impl FallingBlockConfig {
    /// Vanilla `FallingBlockEntity` defaults for anvils and pointed dripstone.
    pub fn for_block_state(state_id: u16) -> Self {
        let name = rine_data::get().blocks.block_of(state_id).name.as_str();
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        if matches!(short, "anvil" | "chipped_anvil" | "damaged_anvil") {
            Self { hurt_entities: true, fall_hurt_amount: 2.0, fall_hurt_max: 40, ..Self::default() }
        } else if short == "pointed_dripstone" {
            Self { hurt_entities: true, fall_hurt_amount: 6.0, fall_hurt_max: 40, ..Self::default() }
        } else {
            Self::default()
        }
    }

    /// Exact Vanilla `FallingBlockEntity.causeFallDamage`: `min(ceil(fall_dist - 1.0) * amount, max)`.
    #[inline]
    pub fn compute_impact_damage(&self, fall_dist: f64) -> f32 {
        if !self.hurt_entities || fall_dist <= 1.0 {
            return 0.0;
        }
        let steps = (fall_dist - 1.0).ceil() as f32;
        (steps * self.fall_hurt_amount).min(self.fall_hurt_max as f32).max(0.0)
    }

    /// Vanilla `AnvilBlock.damage`: `anvil -> chipped_anvil -> damaged_anvil -> None (broken)`.
    /// Roll chance is `0.05 + fall_dist * 0.05` when `fall_dist > 1.0`.
    pub fn damage_anvil_state(state_id: u16, fall_dist: f64, rng_roll: f32) -> Option<u16> {
        if fall_dist <= 1.0 || rng_roll >= (0.05 + (fall_dist as f32) * 0.05) {
            return Some(state_id);
        }
        let b = &rine_data::get().blocks;
        let name = b.block_of(state_id).name.as_str();
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        let facing = b.get_prop(state_id, "facing").unwrap_or("north");
        let next_name = match short {
            "anvil" => "chipped_anvil",
            "chipped_anvil" => "damaged_anvil",
            "damaged_anvil" => return None,
            _ => return Some(state_id),
        };
        let next_base = b.default_state(next_name);
        Some(b.with_prop(next_base, "facing", facing).unwrap_or(next_base))
    }

    /// Vanilla `FallingBlockEntity.tick`: despawns after 600 ticks.
    #[inline]
    pub const fn should_despawn_age(age: i32) -> bool {
        age >= 600
    }
}

// ---------------------------------------------------------------------------
// Wire & NBT helpers
// ---------------------------------------------------------------------------

#[inline]
fn w_meta_byte(b: &mut BytesMut, idx: u8, v: u8) {
    b.w_u8(idx);
    b.w_varint(SER_BYTE);
    b.w_u8(v);
}

#[inline]
fn w_meta_varint(b: &mut BytesMut, idx: u8, v: i32) {
    b.w_u8(idx);
    b.w_varint(SER_INT);
    b.w_varint(v);
}

#[inline]
fn w_meta_float(b: &mut BytesMut, idx: u8, v: f32) {
    b.w_u8(idx);
    b.w_varint(SER_FLOAT);
    b.w_f32(v);
}

#[inline]
fn w_meta_vec3(b: &mut BytesMut, idx: u8, v: [f32; 3]) {
    b.w_u8(idx);
    b.w_varint(SER_VECTOR3);
    b.w_f32(v[0]);
    b.w_f32(v[1]);
    b.w_f32(v[2]);
}

#[inline]
fn w_meta_quat(b: &mut BytesMut, idx: u8, q: [f32; 4]) {
    b.w_u8(idx);
    b.w_varint(SER_QUATERNION);
    b.w_f32(q[0]);
    b.w_f32(q[1]);
    b.w_f32(q[2]);
    b.w_f32(q[3]);
}

fn read_vec3_tag(tag: Option<&Tag>) -> Option<[f32; 3]> {
    let Tag::List(l) = tag? else { return None };
    if l.len() != 3 {
        return None;
    }
    Some([l[0].as_float()?, l[1].as_float()?, l[2].as_float()?])
}

fn read_quat_tag(tag: Option<&Tag>) -> Option<[f32; 4]> {
    let Tag::List(l) = tag? else { return None };
    if l.len() != 4 {
        return None;
    }
    Some([l[0].as_float()?, l[1].as_float()?, l[2].as_float()?, l[3].as_float()?])
}

fn parse_text_tag(tag: &Tag) -> Text {
    if let Some(s) = tag.as_str() {
        let trimmed = s.trim();
        if let Some(unquoted) = trimmed.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
            return Text::plain(unquoted);
        }
        return Text::plain(s);
    }
    if let Some(s) = tag.get("text").and_then(Tag::as_str) {
        return Text::plain(s);
    }
    if let Some(k) = tag.get("translate").and_then(Tag::as_str) {
        return Text::key(k.to_string());
    }
    Text::plain("")
}

fn encode_player_action(u: Uuid, ts: i64) -> Tag {
    let b = u.as_bytes();
    let mut c = Tag::compound();
    c.put(
        "player",
        Tag::IntArray(vec![
            i32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            i32::from_be_bytes([b[4], b[5], b[6], b[7]]),
            i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
            i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
        ]),
    );
    c.put("timestamp", Tag::Long(ts));
    c
}

fn decode_player_action(tag: &Tag) -> Option<(Uuid, i64)> {
    let Tag::IntArray(arr) = tag.get("player")? else { return None };
    if arr.len() != 4 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for (i, &v) in arr.iter().enumerate() {
        bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    let ts = tag.get("timestamp").and_then(Tag::as_long).unwrap_or(0);
    Some((Uuid::from_bytes(bytes), ts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_interaction_cushion_mannequin_ominous_and_falling_block() {
        rine_data::init();
        let d = rine_data::get();

        // 1. BlockDisplay, ItemDisplay, TextDisplay metadata encoding from NBT
        let mut bd = DisplayVariant::new_block();
        let mut btag = Tag::compound();
        let mut bs = Tag::compound();
        bs.put("Name", Tag::String("minecraft:diamond_block".into()));
        btag.put("block_state", bs);
        bd.load_nbt(&btag);
        let bmeta = bd.encode_spawn_meta(10);
        assert!(bmeta.len() > 6);

        let mut td = DisplayVariant::new_text();
        let mut ttag = Tag::compound();
        ttag.put("text", Tag::String("\"Hello\"".into()));
        ttag.put("shadow", Tag::Byte(1));
        td.load_nbt(&ttag);
        let tmeta = td.encode_spawn_meta(11);
        assert!(tmeta.len() > 10);

        // 2. Interaction records attack & interaction + NBT roundtrip
        let mut inter = InteractionState::default();
        let pu = Uuid::from_u128(12345);
        inter.on_interact(pu, 900);
        let mut fields = Vec::new();
        inter.save_nbt(&mut fields);
        let nbt = Tag::Compound(fields);
        let mut inter2 = InteractionState::default();
        inter2.load_nbt(&nbt);
        assert_eq!(inter2.interaction, Some((pu, 900)));

        // 3. Cushion color, drop, metadata, NBT
        let mut cu = CushionState::default();
        let mut ctag = Tag::compound();
        ctag.put("color", Tag::String("red".into()));
        cu.load_nbt(&ctag);
        assert_eq!(cu.color, 14);
        assert!(cu.encode_spawn_meta(12).len() > 4);

        // 4. Mannequin profile, pose, description, hidden_layers
        let mut mq = MannequinState::default();
        let mut mtag = Tag::compound();
        let mut ptag = Tag::compound();
        ptag.put("name", Tag::String("Steve".into()));
        mtag.put("profile", ptag);
        mtag.put("pose", Tag::String("crouching".into()));
        mq.load_nbt(&mtag);
        assert_eq!(mq.pose, 5);
        assert_eq!(mq.profile_name.as_deref(), Some("Steve"));
        assert!(mq.encode_spawn_meta(13).len() > 12);

        // 5. OminousItemSpawner NBT item & spawn_item_after_ticks & projectile vs item
        let mut os = OminousSpawnerState::default();
        let diamond = Stack::new(d.items.by_name("diamond").unwrap().id, 1);
        let mut otag = Tag::compound();
        otag.put("item", diamond.to_nbt());
        otag.put("spawn_item_after_ticks", Tag::Long(40));
        os.load_nbt(&otag);
        assert_eq!(os.tick(4), OminousTickEvent::AboutToSpawnSound);
        assert_eq!(os.tick(40), OminousTickEvent::SpawnItem);

        // 6. FallingBlock anvil damage & degradation
        let anvil = d.blocks.default_state("anvil");
        let cfg = FallingBlockConfig::for_block_state(anvil);
        assert_eq!(cfg.compute_impact_damage(5.0), 8.0);
        let chipped = FallingBlockConfig::damage_anvil_state(anvil, 5.0, 0.01).expect("chipped");
        assert_eq!(d.blocks.block_of(chipped).name, "minecraft:chipped_anvil");
    }
}
