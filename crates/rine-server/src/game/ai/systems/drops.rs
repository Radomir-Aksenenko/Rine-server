//! Pre-resolved zero-string-lookup vanilla 26.3 mob death drop tables for all 90 mob types.
//!
//! Item IDs are resolved once at first access via `OnceLock<DropItemIds>` so mob deaths
//! perform zero string hashing or registry scans on the game thread.

use super::super::mobs::{next_f32, next_int};
use crate::stack::Stack;
use std::sync::OnceLock;

struct DropItems {
    rotten_flesh: u32,
    iron_ingot: u32,
    carrot: u32,
    potato: u32,
    copper_ingot: u32,
    gold_nugget: u32,
    gold_ingot: u32,
    bone: u32,
    arrow: u32,
    coal: u32,
    gunpowder: u32,
    string: u32,
    spider_eye: u32,
    ender_pearl: u32,
    slime_ball: u32,
    magma_cream: u32,
    blaze_rod: u32,
    ghast_tear: u32,
    shulker_shell: u32,
    phantom_membrane: u32,
    breeze_rod: u32,
    prismarine_shard: u32,
    prismarine_crystals: u32,
    cod: u32,
    cooked_cod: u32,
    salmon: u32,
    cooked_salmon: u32,
    pufferfish: u32,
    tropical_fish: u32,
    ink_sac: u32,
    glow_ink_sac: u32,
    porkchop: u32,
    cooked_porkchop: u32,
    beef: u32,
    cooked_beef: u32,
    leather: u32,
    mutton: u32,
    cooked_mutton: u32,
    white_wool: u32,
    chicken: u32,
    cooked_chicken: u32,
    feather: u32,
    rabbit: u32,
    cooked_rabbit: u32,
    rabbit_hide: u32,
    rabbit_foot: u32,
    poppy: u32,
    snowball: u32,
    emerald: u32,
    totem_of_undying: u32,
    saddle: u32,
    redstone: u32,
    glowstone_dust: u32,
    sugar: u32,
    glass_bottle: u32,
    stick: u32,
    nether_star: u32,
    sculk_catalyst: u32,
    seagrass: u32,
    bone_meal: u32,
    wet_sponge: u32,
    bamboo: u32,
    nautilus_shell: u32,
    sulfur: u32,
    wither_skeleton_skull: u32,
}

fn drop_items() -> &'static DropItems {
    static IDS: OnceLock<DropItems> = OnceLock::new();
    IDS.get_or_init(|| {
        let items = &rine_data::get().items;
        let id = |n: &str| items.by_name(n).map_or(0, |i| i.id);
        DropItems {
            rotten_flesh: id("rotten_flesh"),
            iron_ingot: id("iron_ingot"),
            carrot: id("carrot"),
            potato: id("potato"),
            copper_ingot: id("copper_ingot"),
            gold_nugget: id("gold_nugget"),
            gold_ingot: id("gold_ingot"),
            bone: id("bone"),
            arrow: id("arrow"),
            coal: id("coal"),
            gunpowder: id("gunpowder"),
            string: id("string"),
            spider_eye: id("spider_eye"),
            ender_pearl: id("ender_pearl"),
            slime_ball: id("slime_ball"),
            magma_cream: id("magma_cream"),
            blaze_rod: id("blaze_rod"),
            ghast_tear: id("ghast_tear"),
            shulker_shell: id("shulker_shell"),
            phantom_membrane: id("phantom_membrane"),
            breeze_rod: id("breeze_rod"),
            prismarine_shard: id("prismarine_shard"),
            prismarine_crystals: id("prismarine_crystals"),
            cod: id("cod"),
            cooked_cod: id("cooked_cod"),
            salmon: id("salmon"),
            cooked_salmon: id("cooked_salmon"),
            pufferfish: id("pufferfish"),
            tropical_fish: id("tropical_fish"),
            ink_sac: id("ink_sac"),
            glow_ink_sac: id("glow_ink_sac"),
            porkchop: id("porkchop"),
            cooked_porkchop: id("cooked_porkchop"),
            beef: id("beef"),
            cooked_beef: id("cooked_beef"),
            leather: id("leather"),
            mutton: id("mutton"),
            cooked_mutton: id("cooked_mutton"),
            white_wool: id("white_wool"),
            chicken: id("chicken"),
            cooked_chicken: id("cooked_chicken"),
            feather: id("feather"),
            rabbit: id("rabbit"),
            cooked_rabbit: id("cooked_rabbit"),
            rabbit_hide: id("rabbit_hide"),
            rabbit_foot: id("rabbit_foot"),
            poppy: id("poppy"),
            snowball: id("snowball"),
            emerald: id("emerald"),
            totem_of_undying: id("totem_of_undying"),
            saddle: id("saddle"),
            redstone: id("redstone"),
            glowstone_dust: id("glowstone_dust"),
            sugar: id("sugar"),
            glass_bottle: id("glass_bottle"),
            stick: id("stick"),
            nether_star: id("nether_star"),
            sculk_catalyst: id("sculk_catalyst"),
            seagrass: id("seagrass"),
            bone_meal: id("bone_meal"),
            wet_sponge: id("wet_sponge"),
            bamboo: id("bamboo"),
            nautilus_shell: id("nautilus_shell"),
            sulfur: id("gunpowder"),
            wither_skeleton_skull: id("wither_skeleton_skull"),
        }
    })
}

/// Generates vanilla 26.3 death loot drops for any mob type, respecting `on_fire` (cooked meat),
/// `killed_by_player` (rare drops), `slime_size` (only tiny slimes drop slimeballs), and `looting_lvl`.
pub fn mob_drops_full(ty: u16, rng: &mut u64, on_fire: bool, killed_by_player: bool, slime_size: u8) -> Vec<Stack> {
    mob_drops_full_with_looting(ty, rng, on_fire, killed_by_player, slime_size, 0)
}

/// Same as [`mob_drops_full`] with explicit `looting_lvl` (`EnchantedCountIncreaseFunction`).
pub fn mob_drops_full_with_looting(
    ty: u16,
    rng: &mut u64,
    on_fire: bool,
    killed_by_player: bool,
    slime_size: u8,
    looting_lvl: i32,
) -> Vec<Stack> {
    let name = rine_data::get().entities.list.get(ty as usize).map_or("", |t| t.name.as_str());
    let d = drop_items();
    let loot = looting_lvl.max(0);
    let mut out = Vec::new();
    #[inline]
    fn push(out: &mut Vec<Stack>, item: u32, count: i32) {
        if item != 0 && count > 0 {
            out.push(Stack::new(item, count));
        }
    }
    let push_loot = |out: &mut Vec<Stack>, rng: &mut u64, item: u32, base: i32| {
        let extra = if loot > 0 { (loot as f32 * next_f32(rng)).round() as i32 } else { 0 };
        push(out, item, base + extra);
    };

    match name {
        "zombie" | "husk" | "zombie_villager" => {
            let base = next_int(rng, 3);
            push_loot(&mut out, rng, d.rotten_flesh, base);
            if killed_by_player && next_f32(rng) < 0.025 + 0.01 * loot as f32 {
                match next_int(rng, 3) {
                    0 => push(&mut out, d.iron_ingot, 1),
                    1 => push(&mut out, d.carrot, 1),
                    _ => push(&mut out, d.potato, 1),
                }
            }
        }
        "drowned" => {
            let base = next_int(rng, 3);
            push_loot(&mut out, rng, d.rotten_flesh, base);
            if killed_by_player && next_f32(rng) < (1.0 / 9.0) + 0.02 * loot as f32 {
                push(&mut out, d.copper_ingot, 1);
            }
        }
        "zombified_piglin" => {
            let rf = next_int(rng, 2);
            push_loot(&mut out, rng, d.rotten_flesh, rf);
            let gn = next_int(rng, 2);
            push_loot(&mut out, rng, d.gold_nugget, gn);
            if killed_by_player && next_f32(rng) < 0.025 + 0.01 * loot as f32 {
                push(&mut out, d.gold_ingot, 1);
            }
        }
        "zoglin" | "zombie_horse" | "camel_husk" => {
            let base = 1 + next_int(rng, 3);
            push_loot(&mut out, rng, d.rotten_flesh, base);
        }
        "skeleton" | "stray" | "bogged" | "parched" => {
            let b = next_int(rng, 3);
            push_loot(&mut out, rng, d.bone, b);
            let a = next_int(rng, 3);
            push_loot(&mut out, rng, d.arrow, a);
        }
        "skeleton_horse" => {
            let b = next_int(rng, 3);
            push_loot(&mut out, rng, d.bone, b);
        }
        "wither_skeleton" => {
            let b = next_int(rng, 3);
            push_loot(&mut out, rng, d.bone, b);
            if next_int(rng, 3) == 0 {
                push_loot(&mut out, rng, d.coal, 1);
            }
            if killed_by_player && next_f32(rng) < 0.025 + 0.01 * loot as f32 {
                push(&mut out, d.wither_skeleton_skull, 1);
            }
        }
        "creeper" => {
            let g = next_int(rng, 3);
            push_loot(&mut out, rng, d.gunpowder, g);
        }
        "spider" | "cave_spider" => {
            let s = next_int(rng, 3);
            push_loot(&mut out, rng, d.string, s);
            if killed_by_player && next_int(rng, 3) == 0 {
                push_loot(&mut out, rng, d.spider_eye, 1);
            }
        }
        "enderman" => {
            let ep = next_int(rng, 2);
            push_loot(&mut out, rng, d.ender_pearl, ep);
        }
        "slime" => {
            if slime_size <= 1 {
                let sb = next_int(rng, 3);
                push_loot(&mut out, rng, d.slime_ball, sb);
            }
        }
        "magma_cube" => {
            if slime_size > 1 {
                let c = (next_int(rng, 4) - 2).max(0);
                push_loot(&mut out, rng, d.magma_cream, c);
            }
        }
        "sulfur_cube" => {
            if slime_size <= 1 {
                let su = next_int(rng, 2);
                push_loot(&mut out, rng, d.sulfur, su);
            }
        }
        "blaze" => {
            if killed_by_player {
                let br = next_int(rng, 2);
                push_loot(&mut out, rng, d.blaze_rod, br);
            }
        }
        "ghast" => {
            let gt = next_int(rng, 2);
            push_loot(&mut out, rng, d.ghast_tear, gt);
            let gp = next_int(rng, 3);
            push_loot(&mut out, rng, d.gunpowder, gp);
        }
        "shulker" => {
            if next_f32(rng) < 0.5 + 0.0625 * loot as f32 {
                push(&mut out, d.shulker_shell, 1);
            }
        }
        "phantom" => {
            if killed_by_player {
                let pm = next_int(rng, 2);
                push_loot(&mut out, rng, d.phantom_membrane, pm);
            }
        }
        "breeze" => {
            if killed_by_player {
                let br = 1 + next_int(rng, 2);
                push_loot(&mut out, rng, d.breeze_rod, br);
            }
        }
        "guardian" => {
            let ps = next_int(rng, 3);
            push_loot(&mut out, rng, d.prismarine_shard, ps);
            let roll = next_int(rng, 5);
            if roll < 2 {
                push_loot(&mut out, rng, if on_fire { d.cooked_cod } else { d.cod }, 1);
            } else if roll < 4 {
                push_loot(&mut out, rng, d.prismarine_crystals, 1);
            }
        }
        "elder_guardian" => {
            let ps = next_int(rng, 3);
            push_loot(&mut out, rng, d.prismarine_shard, ps);
            if killed_by_player {
                push(&mut out, d.wet_sponge, 1);
            }
            let roll = next_int(rng, 3);
            if roll == 0 {
                push_loot(&mut out, rng, if on_fire { d.cooked_cod } else { d.cod }, 1);
            } else if roll == 1 {
                push_loot(&mut out, rng, d.prismarine_crystals, 1);
            }
        }
        "witch" => {
            // Vanilla 26.3: 1-3 rolls across redstone, glowstone, sugar, spider_eye, glass_bottle, gunpowder, stick
            let rolls = 1 + next_int(rng, 3);
            for _ in 0..rolls {
                let item = match next_int(rng, 7) {
                    0 => d.glowstone_dust,
                    1 => d.sugar,
                    2 => d.redstone,
                    3 => d.spider_eye,
                    4 => d.glass_bottle,
                    5 => d.gunpowder,
                    _ => d.stick,
                };
                let cnt = next_int(rng, 3);
                push_loot(&mut out, rng, item, cnt);
            }
            push(&mut out, d.redstone, 4 + next_int(rng, 5));
        }
        "evoker" => {
            push(&mut out, d.totem_of_undying, 1);
            if killed_by_player {
                let em = next_int(rng, 2);
                push_loot(&mut out, rng, d.emerald, em);
            }
        }
        "vindicator" => {
            if killed_by_player {
                let em = next_int(rng, 2);
                push_loot(&mut out, rng, d.emerald, em);
            }
        }
        "ravager" => {
            push(&mut out, d.saddle, 1);
        }
        "iron_golem" => {
            push(&mut out, d.iron_ingot, 3 + next_int(rng, 3));
            push(&mut out, d.poppy, next_int(rng, 3));
        }
        "copper_golem" => {
            push(&mut out, d.copper_ingot, 1 + next_int(rng, 3));
        }
        "snow_golem" => {
            push(&mut out, d.snowball, next_int(rng, 16));
        }
        "wither" => {
            push(&mut out, d.nether_star, 1);
        }
        "warden" => {
            push(&mut out, d.sculk_catalyst, 1);
        }
        "pig" => {
            let base = 1 + next_int(rng, 3);
            push_loot(&mut out, rng, if on_fire { d.cooked_porkchop } else { d.porkchop }, base);
        }
        "hoglin" => {
            let p = 2 + next_int(rng, 3);
            push_loot(&mut out, rng, if on_fire { d.cooked_porkchop } else { d.porkchop }, p);
            let l = next_int(rng, 2);
            push_loot(&mut out, rng, d.leather, l);
        }
        "cow" | "mooshroom" => {
            let b = 1 + next_int(rng, 3);
            push_loot(&mut out, rng, if on_fire { d.cooked_beef } else { d.beef }, b);
            let l = next_int(rng, 3);
            push_loot(&mut out, rng, d.leather, l);
        }
        "horse" | "donkey" | "mule" | "llama" | "trader_llama" => {
            let l = next_int(rng, 3);
            push_loot(&mut out, rng, d.leather, l);
        }
        "sheep" => {
            let m = 1 + next_int(rng, 2);
            push_loot(&mut out, rng, if on_fire { d.cooked_mutton } else { d.mutton }, m);
            push(&mut out, d.white_wool, 1);
        }
        "chicken" => {
            push(&mut out, if on_fire { d.cooked_chicken } else { d.chicken }, 1);
            let f = next_int(rng, 3);
            push_loot(&mut out, rng, d.feather, f);
        }
        "parrot" => {
            let f = 1 + next_int(rng, 2);
            push_loot(&mut out, rng, d.feather, f);
        }
        "rabbit" => {
            let rh = next_int(rng, 2);
            push_loot(&mut out, rng, d.rabbit_hide, rh);
            let r = next_int(rng, 2);
            push_loot(&mut out, rng, if on_fire { d.cooked_rabbit } else { d.rabbit }, r);
            if killed_by_player && next_f32(rng) < 0.1 + 0.03 * loot as f32 {
                push(&mut out, d.rabbit_foot, 1);
            }
        }
        "cat" => {
            push(&mut out, d.string, next_int(rng, 3));
        }
        "strider" => {
            let s = 2 + next_int(rng, 4);
            push_loot(&mut out, rng, d.string, s);
        }
        "squid" => {
            let i = 1 + next_int(rng, 3);
            push_loot(&mut out, rng, d.ink_sac, i);
        }
        "glow_squid" => {
            let i = 1 + next_int(rng, 3);
            push_loot(&mut out, rng, d.glow_ink_sac, i);
        }
        "cod" => {
            push(&mut out, if on_fire { d.cooked_cod } else { d.cod }, 1);
            if next_int(rng, 20) == 0 {
                push(&mut out, d.bone_meal, 1);
            }
        }
        "salmon" => {
            push(&mut out, if on_fire { d.cooked_salmon } else { d.salmon }, 1);
            if next_int(rng, 20) == 0 {
                push(&mut out, d.bone_meal, 1);
            }
        }
        "pufferfish" => {
            push(&mut out, d.pufferfish, 1);
            if next_int(rng, 20) == 0 {
                push(&mut out, d.bone_meal, 1);
            }
        }
        "tropical_fish" => {
            push(&mut out, d.tropical_fish, 1);
            if next_int(rng, 20) == 0 {
                push(&mut out, d.bone_meal, 1);
            }
        }
        "dolphin" => {
            let c = next_int(rng, 2);
            push_loot(&mut out, rng, if on_fire { d.cooked_cod } else { d.cod }, c);
        }
        "polar_bear" => {
            if next_int(rng, 4) < 3 {
                let c = next_int(rng, 3);
                push_loot(&mut out, rng, if on_fire { d.cooked_cod } else { d.cod }, c);
            } else {
                let s = next_int(rng, 3);
                push_loot(&mut out, rng, if on_fire { d.cooked_salmon } else { d.salmon }, s);
            }
        }
        "turtle" => {
            let sg = next_int(rng, 3);
            push_loot(&mut out, rng, d.seagrass, sg);
        }
        "panda" => {
            push(&mut out, d.bamboo, 1);
        }
        "nautilus" | "zombie_nautilus" => {
            if next_int(rng, 2) == 0 {
                push(&mut out, d.nautilus_shell, 1);
            }
        }
        _ => {}
    }
    out
}
