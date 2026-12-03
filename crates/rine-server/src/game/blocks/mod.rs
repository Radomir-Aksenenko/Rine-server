//! Vanilla block behaviour outside redstone: random ticks, shape updates,
//! scheduled ticks and placement of ordinary blocks (crops, grass, leaves,
//! ice, copper, stairs, fences, fire...).
//!
//! Layout: one file per family. Each family exposes `classify(name)` that
//! claims its blocks with a `Beh` value, and the hooks it implements
//! (`random_tick`, `update_shape`, `tick`, `on_place`, `neighbor_changed`).
//! The dispatchers below route by a per-block table built once at startup,
//! so no strings are compared at run time.
//!
//! Everything here works on the redstone engine's `Lvl` trait, so it runs
//! inside the engine with vanilla neighbor-update order and is unit-tested
//! on the in-memory world of `redstone/tests.rs`.
//!
//! Hooks from the engine (`redstone/engine.rs`):
//! - `update_shape` from `BlockState.updateShape` (after the redstone kinds);
//! - `tick` from scheduled block ticks of blocks the engine does not know;
//! - `on_place` / `neighbor_changed` likewise.
//! Random ticks come from `random::tick`, once per game tick.

pub mod beacon;
pub mod bed;
pub mod beehive;
pub mod bookshelf;
pub mod brewing;
pub mod bubble;
pub mod campfire;
pub mod cauldron;
pub mod conduit;
pub mod copper;
pub mod coral;
pub mod crafter;
pub mod creaking_heart;
pub mod crops;
pub mod decorated_pot;
pub mod dig;
pub mod dispenser;
pub mod dripleaf;
pub mod falling;
pub mod grass;
pub mod interact;
pub mod jukebox;
pub mod leaves;
pub mod anvil;
pub mod enchanting;
pub mod grindstone;
pub mod smithing;
pub mod cartography;
pub mod loom;
pub mod lectern;
pub mod misc;
pub mod near;
pub mod fire;
pub mod plants;
pub mod props;
pub mod random;
pub mod rng;
pub mod shape;
pub mod shelf;
pub mod signs;
pub mod snow;
pub mod spawner_be;
pub mod sulfur;
pub mod test_block;
pub mod tools;
pub mod uses;
pub mod sponge;
pub mod sapling;
pub mod scaffolding;
pub mod sculk;
pub mod sculk_catalyst;
pub mod bonemeal;
mod feature_growth;
pub mod growth;

pub(crate) fn prepare_feature_growth() {
    feature_growth::prepare();
}
#[cfg(test)]
pub mod testw;
#[cfg(test)]
mod parity_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn sky_darken_follows_day_and_weather() {
        use super::sky_darken;
        assert_eq!(sky_darken(6000, 0.0, 0.0), 0);
        // night: 15 * 0.26666668 = 4 -> darken 11
        assert_eq!(sky_darken(18000, 0.0, 0.0), 11);
        // midway down the dusk ramp
        assert_eq!(sky_darken(12768, 0.0, 0.0), 5);
        // dawn wraps over the period
        assert_eq!(sky_darken(24000 + 133, 0.0, 0.0), 0);
        assert_eq!(sky_darken(-1670, 0.0, 0.0), 11);
        // full rain at noon: 15 -> lerp(0.3125, 15, 4) = 11.5625 -> darken 3
        assert_eq!(sky_darken(6000, 1.0, 0.0), 3);
        // thunder: 15 -> lerp(0.52734375, 15, 4) = 9.199 -> darken 5
        assert_eq!(sky_darken(6000, 1.0, 1.0), 5);
    }
}

use super::redstone::engine::Lvl;
use super::redstone::Rs;
use rine_protocol::BlockPos;
pub use rng::Rng;
use std::sync::OnceLock;

/// Active ringing bells (`BellBlockEntity` server-side resonance & raider highlighting).
#[derive(Clone, Copy, Debug, Default)]
pub struct BellRingState {
    pub ticks: i32,
    pub shaking: bool,
    pub resonating: bool,
    pub resonation_ticks: i32,
}

/// Sparse tracker for currently ringing bells (empty when no bell is ringing).
#[derive(Default)]
pub struct BellTracker {
    entries: ahash::AHashMap<(rine_world::DimensionId, BlockPos), BellRingState>,
}

impl BellTracker {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    pub fn on_ring(&mut self, dim: rine_world::DimensionId, pos: BlockPos) {
        let e = self.entries.entry((dim, pos)).or_default();
        e.ticks = 0;
        e.shaking = true;
        e.resonation_ticks = 0;
    }

    pub fn keys(&self) -> Vec<(rine_world::DimensionId, BlockPos)> {
        self.entries.keys().copied().collect()
    }

    #[inline]
    pub fn get_mut(&mut self, dim: rine_world::DimensionId, pos: BlockPos) -> Option<&mut BellRingState> {
        self.entries.get_mut(&(dim, pos))
    }

    #[inline]
    pub fn remove(&mut self, dim: rine_world::DimensionId, pos: BlockPos) {
        self.entries.remove(&(dim, pos));
    }
}

/// Block behaviour state kept on the game.
pub struct State {
    pub random: random::State,
    /// Players by grid cell for fire's player-distance check.
    pub near: near::Grid,
    /// Base seed of the random streams (clock-seeded, as vanilla's level random).
    pub seed: u64,
    /// Per-world Sculk & Vibration listener state (`GameEventDispatcher` / `VibrationSystem`).
    pub sculk: sculk::SculkState,
    /// Tracked `ConduitBlockEntity` positions across loaded chunks.
    pub conduits: conduit::Tracker,
    /// Tracked `PotentSulfurBlockEntity` positions across loaded chunks.
    pub sulfurs: sulfur::Tracker,
    /// Active ringing `BellBlockEntity` positions for raider glowing resonance.
    pub bells: BellTracker,
    /// Tracked `CreakingHeartBlockEntity` positions across loaded chunks.
    pub creaking_hearts: creaking_heart::Tracker,
    /// Tracked `BeehiveBlockEntity` positions across loaded chunks.
    pub beehives: beehive::Tracker,
    /// Tracked `SculkCatalystBlockEntity` positions and active `SculkSpreader` cursors.
    pub sculk_catalysts: sculk_catalyst::Tracker,
}

impl Default for State {
    fn default() -> Self {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
        Self {
            random: Default::default(),
            near: Default::default(),
            seed: t ^ 0x5DEE_CE66_D1CE_4E5B,
            sculk: Default::default(),
            conduits: Default::default(),
            sulfurs: Default::default(),
            bells: Default::default(),
            creaking_hearts: Default::default(),
            beehives: Default::default(),
            sculk_catalysts: Default::default(),
        }
    }
}

/// What the player used (`UseOnContext` / `BlockHitResult`).
#[derive(Clone, Copy, Debug)]
pub struct UseCtx {
    /// Held item id (0 = empty hand) and stack size.
    pub item: u32,
    pub count: i32,
    /// `minecraft:damage` of the held stack.
    pub damage: u16,
    pub main_hand: bool,
    pub creative: bool,
    pub sneaking: bool,
    /// Clicked face (protocol direction id) and cursor on it, 0..1.
    pub face: u8,
    pub cursor: (f32, f32, f32),
    pub yaw: f32,
    /// Player feet position.
    pub pos: [f64; 3],
    /// `Player.canEat(false)`: food bar not full (creative counts as yes).
    pub can_eat: bool,
    /// Item id in the other hand (offhand when using the main hand), 0 = empty.
    pub other: u32,
    /// The clicked sign's block entity, read by the caller (empty otherwise).
    pub sign: signs::SignSnap,
    /// `minecraft:compostable` override: `-1` = default LUT, `-2` = removed, `0..=100` = custom %.
    pub compost_override: i8,
    /// `minecraft:block_transformer` override: `-1` = default LUT, `-2` = removed, `0` = shovel, `1` = hoe, `2` = axe.
    pub transformer_override: i8,
}

/// `InteractionResult` of a use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Res {
    /// Nothing happened; go on with the next step.
    Pass,
    /// `TRY_WITH_EMPTY_HAND`: block ignores the item, try `useWithoutItem`.
    TryEmptyHand,
    /// `FAIL`: stop, no item use, no placement.
    Fail,
    /// `SUCCESS` / `CONSUME`: done, with these effects on the player.
    Done(UseOut),
    /// `BedBlock.useWithoutItem` on a bed half: the game layer runs the player side (`game/sleep.rs`).
    Bed(bed::BedUse),
}

impl Res {
    pub fn done(out: UseOut) -> Self {
        Res::Done(out)
    }
    /// Done with no effect on the player (arm swing only).
    pub fn swing() -> Self {
        Res::Done(UseOut::default())
    }
}

/// Effects on the using player, applied after the block change.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UseOut {
    pub item: ItemOp,
    /// `Player.addItem`, dropped at the player when the inventory is full
    /// (flower back from a pot, honey bottle...). Item id and count.
    pub give: Option<(u32, i32)>,
    /// `FoodData.eat(nutrition, saturationModifier)` (cake slice).
    pub food: Option<(i32, f32)>,
    /// Block entity change of a sign (dye, glow, wax, open the editor).
    pub sign: Option<signs::SignOp>,
}

/// What happens to the held stack.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ItemOp {
    #[default]
    Keep,
    /// `stack.consume(n, player)`: shrink unless creative.
    Shrink(i32),
    /// `stack.hurtAndBreak(n, player, hand)`: wear in survival/adventure.
    Damage(i32),
    /// `ItemUtils.createFilledResult(stack, player, result)`: creative keeps
    /// the stack and gets `result` if it has none; otherwise shrink by one
    /// and the result replaces an emptied stack or goes to the inventory.
    Fill(u32),
    /// `player.setItemInHand(hand, new)` (empty hand takes the flower of a pot).
    Set(u32, i32),
}

/// What a block does. One value per block id.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Beh {
    None,
    /// `RedStoneOreBlock` (lit ore, random tick off).
    RedstoneOre,
    /// `FarmlandBlock` (moisture, trampling, shape).
    Farmland,
    /// `TurtleEggBlock` (hatch on sand at night).
    TurtleEgg,
    /// `SnifferEggBlock` (scheduled hatch stages).
    SnifferEgg,
    /// `DriedGhastBlock` (hydration, scheduled).
    DriedGhast,
    /// `ChorusFlowerBlock` (growth, survival).
    ChorusFlower,
    /// `ChorusPlantBlock` as claimed by misc (shape.rs claims it first: `Chorus`).
    ChorusPlant,
    /// `SpeleothemBlock` (pointed dripstone, sulfur spike).
    Speleothem,
    /// `MangrovePropaguleBlock` (hanging stage).
    Propagule,
    /// `SporeBlossomBlock` (ceiling support).
    SporeBlossom,
    /// Cauldrons: bucket interactions (`cauldron.rs`), stalactite drips
    /// (`AbstractCauldronBlock.tick`) and rain (`snow.rs`).
    Cauldron,
    /// `SpongeBlock` (absorbs water on place and neighbour change).
    Sponge,
    /// `WetSpongeBlock` (no effect in the overworld).
    WetSponge,
    /// `FallingBlock` subclasses without their own rules: sand, red sand,
    /// gravel, anvils.
    Falling,
    /// `ConcretePowderBlock` (turns to concrete next to water).
    ConcretePowder,
    /// `DragonEggBlock` (falls, teleports on use).
    DragonEgg,
    /// `BrushableBlock` (suspicious sand and gravel: falls, no brushing here).
    Brushable,
    /// `CropBlock` and subclasses (wheat, carrots, potatoes, beetroots, torchflower crop).
    Crop,
    /// `StemBlock` (pumpkin, melon).
    Stem,
    /// `NetherWartBlock`.
    NetherWart,
    /// `CocoaBlock`.
    Cocoa,
    /// `SweetBerryBushBlock`.
    SweetBerry,
    /// `PitcherCropBlock`.
    PitcherCrop,
    /// `SpreadingSnowyBlock` (grass_block, mycelium).
    Spreading,
    /// `SnowyBlock` without spreading (podzol): `snowy` only.
    Snowy,
    /// `NyliumBlock` (crimson, warped).
    Nylium,
    MossyCarpet,
    /// `ChangeOverTimeBlock` copper classes (`WeatheringCopper`).
    Copper,
    /// `StairBlock` (shape at placement and on neighbour change).
    Stairs,
    /// `FenceBlock` (north/east/south/west connections).
    Fence,
    /// `IronBarsBlock`: iron bars, copper bars and panes.
    Bars,
    /// `WallBlock` (arms and post).
    Wall,
    /// `FenceGateBlock` (`in_wall`).
    FenceGate,
    /// `DoorBlock` (hinge at placement only).
    Door,
    /// `ChorusPlantBlock` (connections, survival tick).
    Chorus,
    /// `HugeMushroomBlock` (side connections).
    HugeMushroom,
    /// `LeavesBlock` and subclasses (distance, decay).
    Leaves,
    /// `FireBlock`.
    Fire,
    /// `SoulFireBlock`.
    SoulFire,
    /// `IceBlock` (melts in light).
    Ice,
    /// `FrostedIceBlock` (ages, then melts).
    FrostedIce,
    /// `SnowLayerBlock`.
    Snow,
    /// `CactusBlock`.
    Cactus,
    /// `SugarCaneBlock`.
    SugarCane,
    /// `BambooStalkBlock`.
    Bamboo,
    /// `BambooSaplingBlock`.
    BambooSapling,
    /// `GrowingPlantHeadBlock` (kelp, weeping, twisting, cave vines).
    GrowHead,
    /// `GrowingPlantBodyBlock` (the body blocks of the same plants).
    GrowBody,
    /// `MushroomBlock` (spread).
    Mushroom,
    /// `BuddingAmethystBlock`.
    BuddingAmethyst,
    /// `AmethystClusterBlock` (cluster and buds).
    AmethystCluster,
    /// `EyeblossomBlock`.
    Eyeblossom,
    /// `VineBlock`.
    Vine,
    /// `BellBlock` (ring on use and on a rising redstone edge).
    Bell,
    /// `ComposterBlock` (layers, ripening, bone meal).
    Composter,
    /// `FlowerPotBlock` and the potted plants.
    FlowerPot,
    /// `CakeBlock`.
    Cake,
    /// `CandleCakeBlock`.
    CandleCake,
    /// `CandleBlock`.
    Candle,
    /// `RespawnAnchorBlock`.
    RespawnAnchor,
    /// `SaplingBlock` (stage, random tick growth, bone meal).
    Sapling,
    /// `BedBlock` and `AbstractBedBlock` of the 16 colours (`bed.rs`).
    Bed,
    /// `SignBlock` and its subclasses (standing, wall, hanging, wall hanging).
    Sign,
    /// `BigDripleafBlock` (head: tilt, entity tilt, bone meal).
    BigDripleaf,
    /// `BigDripleafStemBlock`.
    DripleafStem,
    /// `SmallDripleafBlock` (two-block plant).
    SmallDripleaf,
    /// `CoralBlock` (live coral blocks that dry out when not touching water).
    CoralBlock,
    /// `CoralPlantBlock` / `BaseCoralPlantBlock` (live & dead coral plants).
    CoralPlant,
    /// `CoralFanBlock` / `BaseCoralFanBlock` (live & dead floor coral fans).
    CoralFan,
    /// `CoralWallFanBlock` / `BaseCoralWallFanBlock` (live & dead wall coral fans).
    CoralWallFan,
    /// `LiquidBlock` for water (schedules bubble columns over soul sand / magma).
    Water,
    /// `BubbleColumnBlock` (propagation, survival, 5-tick updates).
    BubbleColumn,
    /// `PotentSulfurBlock` (26.3 geyser state machine).
    PotentSulfur,
    /// `ScaffoldingBlock` (distance 0..=7, bottom, collapse/fall).
    Scaffolding,
    /// `CreakingHeartBlock` (pale oak log axis frame, awake/dormant/uprooted).
    CreakingHeart,
    /// `SculkCatalystBlock` (`bloom` pulse clear tick).
    SculkCatalyst,
}

struct Table {
    state_beh: Vec<Beh>,
    state_top_full: Vec<bool>,
}

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let beh_by_block: Vec<Beh> = b
            .blocks
            .iter()
            .map(|blk| {
                let n = blk.name.strip_prefix("minecraft:").unwrap_or(&blk.name);
                classify(n)
            })
            .collect();
        let shape_top_full: Vec<bool> = b
            .shapes
            .iter()
            .map(|boxes| {
                (0..16).all(|i| {
                    (0..16).all(|j| {
                        let (x, z) = ((i as f32 + 0.5) / 16.0, (j as f32 + 0.5) / 16.0);
                        boxes.iter().any(|bx| bx[4] >= 1.0 - 1e-6 && bx[0] <= x && x <= bx[3] && bx[2] <= z && z <= bx[5])
                    })
                })
            })
            .collect();
        let state_beh = b.states.iter().map(|s| beh_by_block[s.block as usize]).collect();
        let state_top_full = b.states.iter().map(|s| shape_top_full[s.shape as usize]).collect();
        Table { state_beh, state_top_full }
    })
}

/// Claim a block for a family. Families are asked in order.
fn classify(n: &str) -> Beh {
    if n == "pale_moss_carpet" {
        return Beh::MossyCarpet;
    }
    if let Some(b) = crops::classify(n) {
        return b;
    }
    if let Some(b) = dripleaf::classify(n) {
        return b;
    }
    if let Some(b) = cauldron::classify(n) {
        return b;
    }
    if let Some(b) = sponge::classify(n) {
        return b;
    }
    if let Some(b) = falling::classify(n) {
        return b;
    }
    if let Some(b) = grass::classify(n) {
        return b;
    }
    if let Some(b) = copper::classify(n) {
        return b;
    }
    if let Some(b) = shape::classify(n) {
        return b;
    }
    if let Some(b) = leaves::classify(n) {
        return b;
    }
    if let Some(b) = fire::classify(n) {
        return b;
    }
    if let Some(b) = snow::classify(n) {
        return b;
    }
    if let Some(b) = plants::classify(n) {
        return b;
    }
    if let Some(b) = sapling::classify(n) {
        return b;
    }
    if let Some(b) = misc::classify(n) {
        return b;
    }
    if let Some(b) = bed::classify(n) {
        return b;
    }
    if let Some(b) = uses::classify(n) {
        return b;
    }
    if let Some(b) = signs::classify(n) {
        return b;
    }
    if let Some(b) = coral::classify(n) {
        return b;
    }
    if let Some(b) = bubble::classify(n) {
        return b;
    }
    if let Some(b) = sulfur::classify(n) {
        return b;
    }
    if let Some(b) = scaffolding::classify(n) {
        return b;
    }
    if let Some(b) = creaking_heart::classify(n) {
        return b;
    }
    if let Some(b) = sculk_catalyst::classify(n) {
        return b;
    }
    Beh::None
}

/// Behaviour of the block of a state.
#[inline]
pub fn beh(st: u16) -> Beh {
    table().state_beh[st as usize]
}

/// Block id by name, for families' init-time tables ("wheat").
pub fn block_id(name: &str) -> u16 {
    rine_data::get().blocks.block(name).map(|b| b.id as u16).unwrap_or(u16::MAX)
}

/// Default state by name ("wheat").
pub fn default_state(name: &str) -> u16 {
    rine_data::get().blocks.default_state(name)
}

/// Membership table of a block tag, indexed by block id ("supports_crops").
pub fn block_tag(tag: &str) -> Vec<bool> {
    let d = rine_data::get();
    let mut v = vec![false; d.blocks.blocks.len()];
    if let Some(list) = d.registries.tag("minecraft:block", tag) {
        for e in list {
            if let Some(b) = d.blocks.block(e) {
                v[b.id as usize] = true;
            }
        }
    }
    v
}

/// Item id by name ("wheat_seeds"); 0 if unknown.
#[inline]
pub fn item_id(name: &str) -> u32 {
    rine_data::get().registries.reg("minecraft:item").id_with_default_ns(name).unwrap_or(0)
}

/// `Block.isFaceFull(state.getCollisionShape(..), Direction.UP)`: the top
/// face of the collision shape covers the whole block. Precomputed per
/// state; exact for boxes on the 1/16 grid.
#[inline]
pub fn collision_top_full(st: u16) -> bool {
    table().state_top_full[st as usize]
}

#[inline]
pub fn is_air(st: u16) -> bool {
    rine_data::get().blocks.is_air(st)
}

/// Block id of a state.
#[inline]
pub fn block_of(st: u16) -> u16 {
    rine_data::get().blocks.states[st as usize].block
}

/// `Level.getRawBrightness(pos, 0)`: max of block light and raw sky light.
#[inline]
pub fn raw_brightness<L: Lvl>(l: &L, p: BlockPos) -> u8 {
    l.block_light(p).max(l.sky_light(p))
}

/// `Level.getMaxLocalRawBrightness(pos)`: sky light minus the current sky
/// darkening, against block light.
#[inline]
pub fn local_brightness<L: Lvl>(l: &L, p: BlockPos) -> u8 {
    l.block_light(p).max(l.sky_light(p).saturating_sub(l.sky_darken()))
}

/// `Level.skyDarken` in the overworld: `15 - SKY_LIGHT_LEVEL`, where the
/// attribute is 15 multiplied by the `minecraft:day` timeline track
/// `gameplay/sky_light_level` (linear keyframes, period 24000 on the
/// overworld clock), then the weather layer (`WeatherAttributes`: alpha
/// blend toward 4.0 with alpha 0.3125 for rain, 0.52734375 for thunder,
/// each lerped by its level). `thunder` is the raw thunder level; vanilla
/// `getThunderLevel` multiplies it by the rain level.
pub fn sky_darken(clock: i64, rain: f32, thunder_raw: f32) -> u8 {
    // (ticks, value) keyframes of timeline/day.json
    const K: [(i64, f32); 4] = [(133, 1.0), (11867, 1.0), (13670, 0.266_666_68), (22330, 0.266_666_68)];
    let t = clock.rem_euclid(24000);
    // baked segments: wrap-in, inner, wrap-out (`KeyframeTrackSampler`)
    let segs = [(K[3].0 - 24000, K[3].1, K[0].0, K[0].1), (K[0].0, K[0].1, K[1].0, K[1].1), (K[1].0, K[1].1, K[2].0, K[2].1), (K[2].0, K[2].1, K[3].0, K[3].1), (K[3].0, K[3].1, K[0].0 + 24000, K[0].1)];
    let seg = segs.iter().find(|s| t < s.2).copied().unwrap_or(segs[4]);
    let f = if t <= seg.0 {
        seg.1
    } else if t >= seg.2 {
        seg.3
    } else {
        let a = (t - seg.0) as f32 / (seg.2 - seg.0) as f32;
        seg.1 + a * (seg.3 - seg.1)
    };
    let lerp = |d: f32, a: f32, b: f32| a + d * (b - a);
    let mut v = 15.0f32 * f;
    let thunder = thunder_raw * rain;
    let rain_only = rain - thunder;
    if rain_only > 0.0 {
        v = lerp(rain_only, v, lerp(0.3125, v, 4.0));
    }
    if thunder > 0.0 {
        v = lerp(thunder, v, lerp(0.527_343_75, v, 4.0));
    }
    (15.0 - v.clamp(0.0, 15.0)) as u8
}

/// Game rule value by index, falling back to `default` when the level has no rules.
pub fn rule_int<L: Lvl>(l: &L, idx: &OnceLock<Option<usize>>, name: &str, default: i32) -> i32 {
    let i = *idx.get_or_init(|| super::cmd::rules::GameRules::index(name));
    match (l.rules(), i) {
        (Some(r), Some(i)) => match r.get(i) {
            super::cmd::rules::Value::Int(v) => v,
            super::cmd::rules::Value::Bool(b) => b as i32,
        },
        _ => default,
    }
}

pub fn rule_bool<L: Lvl>(l: &L, idx: &OnceLock<Option<usize>>, name: &str, default: bool) -> bool {
    rule_int(l, idx, name, default as i32) != 0
}

/// What a player's placement looked like (`BlockPlaceContext`).
#[derive(Clone, Copy, Debug)]
pub struct PlaceCtx {
    /// Clicked face of the clicked block (protocol direction id).
    pub face: u8,
    /// Cursor position on the clicked face, 0..1.
    pub cursor: (f32, f32, f32),
    pub yaw: f32,
    pub pitch: f32,
    pub sneaking: bool,
    /// The clicked block (the placed block is there or next to it).
    pub clicked: BlockPos,
}

// ------------------------------------------------------------------ dispatch

/// `Block.getStateForPlacement` corrections for this family's blocks, run
/// after the generic placement in `place.rs` and the redstone engine's.
/// Read-only. None means the block cannot be placed.
pub fn placement<L: Lvl>(l: &L, st: u16, pos: BlockPos, ctx: &PlaceCtx) -> Option<u16> {
    match beh(st) {
        Beh::Stairs | Beh::Fence | Beh::Bars | Beh::Wall | Beh::FenceGate | Beh::Door | Beh::Chorus | Beh::HugeMushroom => shape::placement(l, st, pos, ctx),
        Beh::Leaves => Some(leaves::placement(l, st, pos)),
        Beh::ChorusPlant => Some(misc::chorus_placement(l, st, pos)),
        Beh::Speleothem => misc::speleothem_placement(l, st, pos, ctx),
        Beh::Bamboo | Beh::GrowHead | Beh::GrowBody | Beh::Vine | Beh::AmethystCluster => plants::placement(l, st, pos, ctx),
        Beh::Sign => signs::placement(l, st, pos, ctx),
        Beh::BigDripleaf | Beh::SmallDripleaf => dripleaf::placement(l, st, pos, ctx),
        Beh::ConcretePowder => Some(falling::placement(l, st, pos)),
        Beh::CoralBlock | Beh::CoralPlant | Beh::CoralFan | Beh::CoralWallFan => coral::placement(l, st, pos, ctx),
        Beh::PotentSulfur => Some(sulfur::placement(l, st, pos)),
        Beh::Scaffolding => scaffolding::placement(l, st, pos, ctx),
        Beh::CreakingHeart => Some(creaking_heart::placement(l, st, pos)),
        _ => Some(st),
    }
}

/// `BlockState.randomTick`. Only called for states with the vanilla
/// `isRandomlyTicking` flag.
pub fn random_tick<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, rng: &mut Rng) {
    match beh(st) {
        Beh::None | Beh::Stairs | Beh::Fence | Beh::Bars | Beh::Wall | Beh::FenceGate | Beh::Door | Beh::Chorus | Beh::HugeMushroom => {}
        Beh::Fire | Beh::SoulFire => {}
        Beh::Crop | Beh::Stem | Beh::NetherWart | Beh::Cocoa | Beh::SweetBerry | Beh::PitcherCrop => crops::random_tick(rs, l, st, pos, rng),
        Beh::Spreading | Beh::Nylium => grass::random_tick(rs, l, st, pos, rng),
        Beh::Snowy => {}
        Beh::Copper => copper::random_tick(rs, l, st, pos, rng),
        Beh::Leaves => leaves::random_tick(rs, l, st, pos),
        Beh::Ice | Beh::FrostedIce | Beh::Snow => snow::random_tick(rs, l, st, pos),
        Beh::Sapling => sapling::random_tick(rs, l, st, pos, rng),
        Beh::RedstoneOre | Beh::Farmland | Beh::TurtleEgg | Beh::DriedGhast | Beh::ChorusFlower | Beh::Speleothem | Beh::Propagule => misc::random_tick(rs, l, st, pos, rng),
        Beh::Cactus | Beh::SugarCane | Beh::Bamboo | Beh::BambooSapling | Beh::GrowHead | Beh::Mushroom | Beh::BuddingAmethyst | Beh::Eyeblossom | Beh::Vine => plants::random_tick(rs, l, st, pos, rng),
        Beh::GrowBody | Beh::AmethystCluster => {}
        Beh::FlowerPot => plants::potted_eye_random_tick(rs, l, st, pos),
        #[allow(unreachable_patterns)]
        _ => {}
    }
}

/// `FluidState.randomTick` (only lava ticks randomly): fire from lava.
pub fn fluid_random_tick<L: Lvl>(rs: &mut Rs, l: &mut L, _st: u16, pos: BlockPos, rng: &mut Rng) {
    fire::lava_random_tick(rs, l, pos, rng);
}

/// `ServerLevel.tickPrecipitation` at column (x, z): ice, snow layers,
/// `handlePrecipitation` of the block below the top.
pub fn precipitation<L: Lvl>(rs: &mut Rs, l: &mut L, x: i32, z: i32, rng: &mut Rng) {
    snow::precipitation(rs, l, x, z, rng);
}

/// `BlockState.updateShape` for blocks the redstone engine does not handle.
/// `dir` points from `pos` to the changed neighbor `npos`, now `nst`.
pub fn update_shape<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, dir: u8, npos: BlockPos, nst: u16) -> u16 {
    // Vanilla `SimpleWaterloggedBlock.updateShape`: any waterlogged block schedules a water fluid tick.
    if props::getb(st, props::Pr::Waterlogged) {
        l.schedule_water_tick(pos);
    }
    match beh(st) {
        Beh::None | Beh::Door => st,
        Beh::Crop | Beh::Stem | Beh::NetherWart | Beh::Cocoa | Beh::SweetBerry | Beh::PitcherCrop => crops::update_shape(rs, l, st, pos, dir, npos, nst),
        Beh::Spreading | Beh::Snowy => grass::update_shape(st, dir, nst),
        Beh::Cactus | Beh::SugarCane | Beh::Bamboo | Beh::BambooSapling | Beh::GrowHead | Beh::GrowBody | Beh::Mushroom | Beh::AmethystCluster | Beh::Vine => plants::update_shape(rs, l, st, pos, dir, npos, nst),
        Beh::Sapling => sapling::update_shape(&*l, st, pos),
        Beh::BuddingAmethyst | Beh::Eyeblossom => st,
        Beh::Nylium => st,
        Beh::MossyCarpet => feature_growth::carpet_update_shape(rs, l, st, pos),
        Beh::Copper => st,
        Beh::Stairs | Beh::Fence | Beh::Bars | Beh::Wall | Beh::FenceGate | Beh::Chorus | Beh::HugeMushroom => shape::update_shape(rs, l, st, pos, dir, npos, nst),
        Beh::Falling | Beh::ConcretePowder | Beh::DragonEgg | Beh::Brushable => falling::update_shape(rs, l, st, pos),
        Beh::Leaves => leaves::update_shape(rs, l, st, pos, nst),
        Beh::Fire | Beh::SoulFire => fire::update_shape(rs, l, st, pos, dir, npos, nst),
        Beh::Snow => snow::update_shape(l, st, pos),
        Beh::Ice | Beh::FrostedIce => st,
        Beh::Farmland | Beh::DriedGhast | Beh::ChorusFlower | Beh::ChorusPlant | Beh::Speleothem | Beh::SporeBlossom => misc::update_shape(rs, l, st, pos, dir, nst),
        Beh::Bed => bed::update_shape(st, dir, nst),
        Beh::BigDripleaf | Beh::DripleafStem | Beh::SmallDripleaf => dripleaf::update_shape(rs, l, st, pos, dir, nst),
        Beh::CoralBlock | Beh::CoralPlant | Beh::CoralFan | Beh::CoralWallFan => coral::update_shape(rs, l, st, pos, dir),
        Beh::Water => bubble::water_update_shape(rs, l, st, pos, dir, nst),
        Beh::BubbleColumn => bubble::bubble_update_shape(rs, l, st, pos, dir, nst),
        Beh::PotentSulfur => sulfur::update_shape(l, st, pos),
        Beh::Scaffolding => scaffolding::update_shape(rs, l, st, pos),
        Beh::CreakingHeart => creaking_heart::update_shape(rs, l, st, pos),
        #[allow(unreachable_patterns)]
        _ => st,
    }
}

/// A scheduled tick came due for a block the engine does not know.
pub fn tick<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    match beh(st) {
        Beh::Cactus | Beh::SugarCane | Beh::Bamboo | Beh::GrowHead | Beh::GrowBody | Beh::Eyeblossom => plants::tick(rs, l, st, pos),
        Beh::Chorus => shape::tick(rs, l, st, pos),
        Beh::BigDripleaf | Beh::DripleafStem => dripleaf::tick(rs, l, st, pos),
        Beh::Leaves => leaves::tick(rs, l, st, pos),
        Beh::Fire => fire::tick(rs, l, st, pos),
        Beh::FrostedIce => snow::tick(rs, l, st, pos),
        Beh::Composter => uses::tick(rs, l, st, pos),
        Beh::Falling | Beh::ConcretePowder | Beh::DragonEgg | Beh::Brushable => falling::tick(rs, l, st, pos),
        Beh::CoralBlock | Beh::CoralPlant | Beh::CoralFan | Beh::CoralWallFan => coral::tick(rs, l, st, pos),
        Beh::Water => bubble::water_tick(rs, l, st, pos),
        Beh::BubbleColumn => bubble::bubble_tick(rs, l, st, pos),
        Beh::Scaffolding => scaffolding::tick(rs, l, st, pos),
        Beh::CreakingHeart => creaking_heart::tick(rs, l, st, pos),
        Beh::SculkCatalyst => {
            if sculk_catalyst::is_blooming(st) {
                super::redstone::engine::set_block(
                    rs,
                    l,
                    pos,
                    sculk_catalyst::with_bloom(st, false),
                    super::redstone::engine::fl::ALL,
                    super::redstone::engine::UPDATE_LIMIT,
                );
            }
        }
        _ => misc::tick(rs, l, st, pos),
    }
}

/// `BlockState.onPlace` for blocks the engine does not know.
pub fn on_place<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, old: u16) {
    match beh(st) {
        Beh::Fire | Beh::SoulFire => fire::on_place(rs, l, st, pos, old),
        Beh::FrostedIce => snow::on_place(rs, l, pos),
        Beh::SnifferEgg => misc::on_place(rs, l, st, pos),
        Beh::Composter => uses::on_place(rs, l, st, pos),
        Beh::Sponge | Beh::WetSponge => sponge::on_place(rs, l, st, pos, old),
        Beh::Falling | Beh::ConcretePowder | Beh::DragonEgg | Beh::Brushable => falling::on_place(rs, l, st, pos),
        Beh::CoralPlant | Beh::CoralFan | Beh::CoralWallFan => coral::on_place(rs, l, st, pos),
        Beh::Water => bubble::water_on_place(rs, l, st, pos),
        Beh::PotentSulfur => sulfur::on_place(rs, l, st, pos),
        Beh::Scaffolding => scaffolding::on_place(rs, l, pos),
        _ => {}
    }
}

/// `setPlacedBy` for blocks the redstone engine does not know.
pub fn placed_by<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    if beh(st) == Beh::CoralBlock {
        coral::placed_by(rs, l, st, pos);
    }
}

/// `BlockState.handleNeighborChanged` for blocks the engine does not know.
pub fn neighbor_changed<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, from: u16) {
    match beh(st) {
        Beh::FrostedIce => snow::neighbor_changed(rs, l, pos, from),
        Beh::Bell => uses::neighbor_changed(rs, l, st, pos),
        Beh::BigDripleaf => dripleaf::neighbor_changed(rs, l, st, pos),
        Beh::Sponge => sponge::neighbor_changed(rs, l, pos),
        Beh::Water => bubble::water_neighbor_changed(rs, l, st, pos),
        _ => {}
    }
}
#[cfg(test)]
mod getbench;
