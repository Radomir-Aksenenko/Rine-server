//! Pre-resolved zero-string-lookup vanilla 26.3 mob death drop tables for all 90 mob types.
//!
//! Item IDs are resolved once at first access via `OnceLock<DropItemIds>` so mob deaths
//! perform zero string hashing or registry scans on the game thread.

use super::mobs::next_int;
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
        }
    })
}

/// Generates vanilla 26.3 death loot drops for any mob type, respecting `on_fire` (cooked meat),
/// `killed_by_player` (rare drops), and `slime_size` (only tiny slimes drop slimeballs).
pub fn mob_drops_full(ty: u16, rng: &mut u64, on_fire: bool, killed_by_player: bool, slime_size: u8) -> Vec<Stack> {
    let name = rine_data::get().entities.list.get(ty as usize).map_or("", |t| t.name.as_str());
    let d = drop_items();
    let mut out = Vec::new();
    let mut push = |item: u32, count: i32| {
        if item != 0 && count > 0 {
            out.push(Stack::new(item, count));
        }
    };

    match name {
        "zombie" | "husk" | "zombie_villager" => {
            push(d.rotten_flesh, next_int(rng, 3));
            if killed_by_player && next_int(rng, 40) == 0 {
                match next_int(rng, 3) {
                    0 => push(d.iron_ingot, 1),
                    1 => push(d.carrot, 1),
                    _ => push(d.potato, 1),
                }
            }
        }
        "drowned" => {
            push(d.rotten_flesh, next_int(rng, 3));
            if killed_by_player && next_int(rng, 9) == 0 {
                push(d.copper_ingot, 1);
            }
        }
        "zombified_piglin" => {
            push(d.rotten_flesh, next_int(rng, 2));
            push(d.gold_nugget, next_int(rng, 2));
            if killed_by_player && next_int(rng, 40) == 0 {
                push(d.gold_ingot, 1);
            }
        }
        "zoglin" | "zombie_horse" | "camel_husk" => {
            push(d.rotten_flesh, 1 + next_int(rng, 3));
        }
        "skeleton" | "stray" | "bogged" | "parched" => {
            push(d.bone, next_int(rng, 3));
            push(d.arrow, next_int(rng, 3));
        }
        "skeleton_horse" => {
            push(d.bone, next_int(rng, 3));
        }
        "wither_skeleton" => {
            push(d.bone, next_int(rng, 3));
            if next_int(rng, 3) == 0 {
                push(d.coal, 1);
            }
        }
        "creeper" => {
            push(d.gunpowder, next_int(rng, 3));
        }
        "spider" | "cave_spider" => {
            push(d.string, next_int(rng, 3));
            if killed_by_player && next_int(rng, 3) == 0 {
                push(d.spider_eye, 1);
            }
        }
        "enderman" => {
            push(d.ender_pearl, next_int(rng, 2));
        }
        "slime" => {
            if slime_size <= 1 {
                push(d.slime_ball, next_int(rng, 3));
            }
        }
        "magma_cube" => {
            if slime_size > 1 {
                let c = next_int(rng, 4) - 2;
                if c > 0 {
                    push(d.magma_cream, c);
                }
            }
        }
        "sulfur_cube" => {
            if slime_size <= 1 {
                push(d.sulfur, next_int(rng, 2));
            }
        }
        "blaze" => {
            if killed_by_player {
                push(d.blaze_rod, next_int(rng, 2));
            }
        }
        "ghast" => {
            push(d.ghast_tear, next_int(rng, 2));
            push(d.gunpowder, next_int(rng, 3));
        }
        "shulker" => {
            if next_int(rng, 2) == 0 {
                push(d.shulker_shell, 1);
            }
        }
        "phantom" => {
            if killed_by_player {
                push(d.phantom_membrane, next_int(rng, 2));
            }
        }
        "breeze" => {
            if killed_by_player {
                push(d.breeze_rod, 1 + next_int(rng, 2));
            }
        }
        "guardian" => {
            push(d.prismarine_shard, next_int(rng, 3));
            let roll = next_int(rng, 5);
            if roll < 2 {
                push(if on_fire { d.cooked_cod } else { d.cod }, 1);
            } else if roll < 4 {
                push(d.prismarine_crystals, 1);
            }
        }
        "elder_guardian" => {
            push(d.prismarine_shard, next_int(rng, 3));
            if killed_by_player {
                push(d.wet_sponge, 1);
            }
            let roll = next_int(rng, 3);
            if roll == 0 {
                push(if on_fire { d.cooked_cod } else { d.cod }, 1);
            } else if roll == 1 {
                push(d.prismarine_crystals, 1);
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
                push(item, next_int(rng, 3));
            }
            push(d.redstone, 4 + next_int(rng, 5));
        }
        "evoker" => {
            push(d.totem_of_undying, 1);
            if killed_by_player {
                push(d.emerald, next_int(rng, 2));
            }
        }
        "vindicator" => {
            if killed_by_player {
                push(d.emerald, next_int(rng, 2));
            }
        }
        "ravager" => {
            push(d.saddle, 1);
        }
        "iron_golem" => {
            push(d.iron_ingot, 3 + next_int(rng, 3));
            push(d.poppy, next_int(rng, 3));
        }
        "copper_golem" => {
            push(d.copper_ingot, 1 + next_int(rng, 3));
        }
        "snow_golem" => {
            push(d.snowball, next_int(rng, 16));
        }
        "wither" => {
            push(d.nether_star, 1);
        }
        "warden" => {
            push(d.sculk_catalyst, 1);
        }
        "pig" => {
            push(if on_fire { d.cooked_porkchop } else { d.porkchop }, 1 + next_int(rng, 3));
        }
        "hoglin" => {
            push(if on_fire { d.cooked_porkchop } else { d.porkchop }, 2 + next_int(rng, 3));
            push(d.leather, next_int(rng, 2));
        }
        "cow" | "mooshroom" => {
            push(if on_fire { d.cooked_beef } else { d.beef }, 1 + next_int(rng, 3));
            push(d.leather, next_int(rng, 3));
        }
        "horse" | "donkey" | "mule" | "llama" | "trader_llama" => {
            push(d.leather, next_int(rng, 3));
        }
        "sheep" => {
            push(if on_fire { d.cooked_mutton } else { d.mutton }, 1 + next_int(rng, 2));
            push(d.white_wool, 1);
        }
        "chicken" => {
            push(if on_fire { d.cooked_chicken } else { d.chicken }, 1);
            push(d.feather, next_int(rng, 3));
        }
        "parrot" => {
            push(d.feather, 1 + next_int(rng, 2));
        }
        "rabbit" => {
            push(d.rabbit_hide, next_int(rng, 2));
            push(if on_fire { d.cooked_rabbit } else { d.rabbit }, next_int(rng, 2));
            if killed_by_player && next_int(rng, 10) == 0 {
                push(d.rabbit_foot, 1);
            }
        }
        "cat" => {
            push(d.string, next_int(rng, 3));
        }
        "strider" => {
            push(d.string, 2 + next_int(rng, 4));
        }
        "squid" => {
            push(d.ink_sac, 1 + next_int(rng, 3));
        }
        "glow_squid" => {
            push(d.glow_ink_sac, 1 + next_int(rng, 3));
        }
        "cod" => {
            push(if on_fire { d.cooked_cod } else { d.cod }, 1);
            if next_int(rng, 20) == 0 {
                push(d.bone_meal, 1);
            }
        }
        "salmon" => {
            push(if on_fire { d.cooked_salmon } else { d.salmon }, 1);
            if next_int(rng, 20) == 0 {
                push(d.bone_meal, 1);
            }
        }
        "pufferfish" => {
            push(d.pufferfish, 1);
            if next_int(rng, 20) == 0 {
                push(d.bone_meal, 1);
            }
        }
        "tropical_fish" => {
            push(d.tropical_fish, 1);
            if next_int(rng, 20) == 0 {
                push(d.bone_meal, 1);
            }
        }
        "dolphin" => {
            push(if on_fire { d.cooked_cod } else { d.cod }, next_int(rng, 2));
        }
        "polar_bear" => {
            if next_int(rng, 4) < 3 {
                push(if on_fire { d.cooked_cod } else { d.cod }, next_int(rng, 3));
            } else {
                push(if on_fire { d.cooked_salmon } else { d.salmon }, next_int(rng, 3));
            }
        }
        "turtle" => {
            push(d.seagrass, next_int(rng, 3));
        }
        "panda" => {
            push(d.bamboo, 1);
        }
        "nautilus" | "zombie_nautilus" => {
            if next_int(rng, 2) == 0 {
                push(d.nautilus_shell, 1);
            }
        }
        _ => {}
    }
    out
}
