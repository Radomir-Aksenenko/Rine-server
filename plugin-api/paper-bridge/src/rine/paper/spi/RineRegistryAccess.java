package rine.paper.spi;

import io.papermc.paper.block.pot.PotPatternType;
import io.papermc.paper.datacomponent.DataComponentType;
import io.papermc.paper.dialog.Dialog;
import io.papermc.paper.entity.poi.PoiType;
import io.papermc.paper.registry.RegistryAccess;
import io.papermc.paper.registry.RegistryKey;
import io.papermc.paper.registry.TypedKey;
import io.papermc.paper.registry.tag.TagKey;
import net.kyori.adventure.key.Key;
import org.bukkit.Art;
import org.bukkit.Fluid;
import org.bukkit.GameEvent;
import org.bukkit.GameRule;
import org.bukkit.JukeboxSong;
import org.bukkit.Keyed;
import org.bukkit.Material;
import org.bukkit.MusicInstrument;
import org.bukkit.NamespacedKey;
import org.bukkit.Particle;
import org.bukkit.Registry;
import org.bukkit.Sound;
import org.bukkit.Statistic;
import org.bukkit.attribute.Attribute;
import org.bukkit.block.Biome;
import org.bukkit.block.BlockType;
import org.bukkit.block.banner.PatternType;
import org.bukkit.damage.DamageType;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.entity.Cat;
import org.bukkit.entity.Chicken;
import org.bukkit.entity.Cow;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Frog;
import org.bukkit.entity.Pig;
import org.bukkit.entity.SulfurCube;
import org.bukkit.entity.Villager;
import org.bukkit.entity.Wolf;
import org.bukkit.entity.ZombieNautilus;
import org.bukkit.entity.memory.MemoryKey;
import org.bukkit.generator.structure.Structure;
import org.bukkit.generator.structure.StructureType;
import org.bukkit.inventory.ItemType;
import org.bukkit.inventory.MenuType;
import org.bukkit.inventory.meta.trim.TrimMaterial;
import org.bukkit.inventory.meta.trim.TrimPattern;
import org.bukkit.loot.LootTables;
import org.bukkit.map.MapCursor;
import org.bukkit.potion.PotionEffectType;
import org.bukkit.potion.PotionType;
import rine.paper.Proxies;

import java.util.Collection;
import java.util.Collections;
import java.util.Iterator;
import java.util.List;
import java.util.Map;
import java.util.NoSuchElementException;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.Consumer;
import java.util.stream.Stream;

/**
 * ServiceLoader SPI for `io.papermc.paper.registry.RegistryAccess`.
 * Maps ALL Paper 26.3 `RegistryKey` constants and legacy registry classes, pre-seeding Vanilla
 * entries while dynamically synthesizing any requested key so `getOrThrow` never fails.
 */
@SuppressWarnings({"unchecked", "removal"})
public final class RineRegistryAccess implements RegistryAccess {
    private static final Map<RegistryKey<?>, Class<?>> KEY_TO_CLASS = new ConcurrentHashMap<>();
    private static final Map<Class<?>, RegistryKey<?>> CLASS_TO_KEY = new ConcurrentHashMap<>();

    static {
        map(RegistryKey.GAME_EVENT, GameEvent.class);
        map(RegistryKey.STRUCTURE_TYPE, StructureType.class);
        map(RegistryKey.MOB_EFFECT, PotionEffectType.class);
        map(RegistryKey.BLOCK, BlockType.class);
        map(RegistryKey.ITEM, ItemType.class);
        map(RegistryKey.VILLAGER_PROFESSION, Villager.Profession.class);
        map(RegistryKey.POINT_OF_INTEREST_TYPE, PoiType.class);
        map(RegistryKey.VILLAGER_TYPE, Villager.Type.class);
        map(RegistryKey.MAP_DECORATION_TYPE, MapCursor.Type.class);
        map(RegistryKey.MENU, MenuType.class);
        map(RegistryKey.ATTRIBUTE, Attribute.class);
        map(RegistryKey.FLUID, Fluid.class);
        map(RegistryKey.SOUND_EVENT, Sound.class);
        map(RegistryKey.DATA_COMPONENT_TYPE, DataComponentType.class);
        map(RegistryKey.GAME_RULE, GameRule.class);
        map(RegistryKey.BIOME, Biome.class);
        map(RegistryKey.STRUCTURE, Structure.class);
        map(RegistryKey.TRIM_MATERIAL, TrimMaterial.class);
        map(RegistryKey.TRIM_PATTERN, TrimPattern.class);
        map(RegistryKey.DAMAGE_TYPE, DamageType.class);
        map(RegistryKey.WOLF_VARIANT, Wolf.Variant.class);
        map(RegistryKey.WOLF_SOUND_VARIANT, Wolf.SoundVariant.class);
        map(RegistryKey.ENCHANTMENT, Enchantment.class);
        map(RegistryKey.JUKEBOX_SONG, JukeboxSong.class);
        map(RegistryKey.BANNER_PATTERN, PatternType.class);
        map(RegistryKey.DECORATED_POT_PATTERN, PotPatternType.class);
        map(RegistryKey.PAINTING_VARIANT, Art.class);
        map(RegistryKey.INSTRUMENT, MusicInstrument.class);
        map(RegistryKey.CAT_VARIANT, Cat.Type.class);
        map(RegistryKey.CAT_SOUND_VARIANT, Cat.SoundVariant.class);
        map(RegistryKey.FROG_VARIANT, Frog.Variant.class);
        map(RegistryKey.CHICKEN_VARIANT, Chicken.Variant.class);
        map(RegistryKey.CHICKEN_SOUND_VARIANT, Chicken.SoundVariant.class);
        map(RegistryKey.COW_VARIANT, Cow.Variant.class);
        map(RegistryKey.COW_SOUND_VARIANT, Cow.SoundVariant.class);
        map(RegistryKey.PIG_VARIANT, Pig.Variant.class);
        map(RegistryKey.PIG_SOUND_VARIANT, Pig.SoundVariant.class);
        map(RegistryKey.ZOMBIE_NAUTILUS_VARIANT, ZombieNautilus.Variant.class);
        map(RegistryKey.SULFUR_CUBE_ARCHETYPE, SulfurCube.Archetype.class);
        map(RegistryKey.DIALOG, Dialog.class);
        map(RegistryKey.ENTITY_TYPE, EntityType.class);
        map(RegistryKey.PARTICLE_TYPE, Particle.class);
        map(RegistryKey.POTION, PotionType.class);
        map(RegistryKey.MEMORY_MODULE_TYPE, MemoryKey.class);
    }

    private static void map(RegistryKey<?> rk, Class<?> cls) {
        KEY_TO_CLASS.put(rk, cls);
        CLASS_TO_KEY.put(cls, rk);
    }

    private final Map<Class<?>, Registry<?>> byClass = new ConcurrentHashMap<>();
    private final Map<RegistryKey<?>, Registry<?>> byKey = new ConcurrentHashMap<>();

    @Override
    public <T extends Keyed> Registry<T> getRegistry(Class<T> type) {
        if (type == null) return null;
        Registry<?> reg = byClass.get(type);
        if (reg != null) return (Registry<T>) reg;

        RegistryKey<?> rk = CLASS_TO_KEY.get(type);
        if (rk != null) {
            reg = byKey.get(rk);
            if (reg != null) {
                Registry<?> prev = byClass.putIfAbsent(type, reg);
                return (Registry<T>) (prev != null ? prev : reg);
            }
        }
        Registry<T> created = createRegistryFor((RegistryKey<T>) rk, type);
        if (rk != null) {
            Registry<?> prevKey = byKey.putIfAbsent(rk, created);
            if (prevKey != null) created = (Registry<T>) prevKey;
        }
        Registry<?> prevCls = byClass.putIfAbsent(type, created);
        return (Registry<T>) (prevCls != null ? prevCls : created);
    }

    @Override
    public <T extends Keyed> Registry<T> getRegistry(RegistryKey<T> registryKey) {
        if (registryKey == null) return null;
        Registry<?> reg = byKey.get(registryKey);
        if (reg != null) return (Registry<T>) reg;

        Class<?> elemType = KEY_TO_CLASS.get(registryKey);
        if (elemType != null) {
            reg = byClass.get(elemType);
            if (reg != null) {
                Registry<?> prev = byKey.putIfAbsent(registryKey, reg);
                return (Registry<T>) (prev != null ? prev : reg);
            }
        }
        Registry<T> created = createRegistryFor(registryKey, elemType);
        Registry<?> prevKey = byKey.putIfAbsent(registryKey, created);
        if (prevKey != null) created = (Registry<T>) prevKey;
        if (elemType != null) {
            byClass.putIfAbsent(elemType, created);
        }
        return created;
    }

    private static <T extends Keyed> Registry<T> createRegistryFor(RegistryKey<T> rk, Class<?> elemType) {
        DynamicRegistryImpl<T> impl = new DynamicRegistryImpl<>(rk, elemType);
        impl.seed();
        return impl;
    }

    public static final class DynamicRegistryImpl<T extends Keyed> implements Registry<T> {
        private final RegistryKey<T> registryKey;
        private final Class<?> elemType;
        private final Map<NamespacedKey, T> map = new ConcurrentHashMap<>();
        private final Set<NamespacedKey> seededKeys = ConcurrentHashMap.newKeySet();

        DynamicRegistryImpl(RegistryKey<T> registryKey, Class<?> elemType) {
            this.registryKey = registryKey;
            this.elemType = elemType;
        }

        void seed() {
            if (elemType == ItemType.class || elemType == BlockType.class) {
                for (Material m : Material.values()) {
                    if (!m.isLegacy()) seededKeys.add(m.getKey());
                }
            } else if (elemType != null && elemType.isEnum() && Keyed.class.isAssignableFrom(elemType)) {
                Object[] constants = elemType.getEnumConstants();
                if (constants != null) {
                    for (Object c : constants) {
                        T kt = (T) c;
                        try {
                            NamespacedKey k = kt.getKey();
                            if (k != null) map.put(k, kt);
                        } catch (Throwable ignored) {}
                    }
                }
            } else if (elemType == Enchantment.class) {
                seedMinecraftKeys(
                    "protection", "fire_protection", "feather_falling", "blast_protection", "projectile_protection",
                    "respiration", "aqua_affinity", "thorns", "depth_strider", "frost_walker", "binding_curse",
                    "sharpness", "smite", "bane_of_arthropods", "knockback", "fire_aspect", "looting", "sweeping_edge",
                    "efficiency", "silk_touch", "unbreaking", "fortune", "power", "punch", "flame", "infinity",
                    "luck_of_the_sea", "lure", "loyalty", "impaling", "riptide", "channeling", "multishot",
                    "quick_charge", "piercing", "density", "breach", "wind_burst", "mending", "vanishing_curse",
                    "soul_speed", "swift_sneak", "lunge"
                );
            } else if (elemType == PotionEffectType.class) {
                seedMinecraftKeys(
                    "speed", "slowness", "haste", "mining_fatigue", "strength", "instant_health", "instant_damage",
                    "jump_boost", "nausea", "regeneration", "resistance", "fire_resistance", "water_breathing",
                    "invisibility", "blindness", "night_vision", "hunger", "weakness", "poison", "wither",
                    "health_boost", "absorption", "saturation", "glowing", "levitation", "luck", "unluck",
                    "slow_falling", "conduit_power", "dolphins_grace", "bad_omen", "hero_of_the_village",
                    "darkness", "trial_omen", "raid_omen", "wind_charged", "weaving", "oozing", "infested",
                    "breath_of_the_nautilus"
                );
            } else if (elemType == Biome.class) {
                seedMinecraftKeys(
                    "the_void", "plains", "sunflower_plains", "snowy_plains", "ice_spikes", "desert", "swamp",
                    "mangrove_swamp", "forest", "flower_forest", "birch_forest", "dark_forest", "pale_garden",
                    "old_growth_birch_forest", "old_growth_pine_taiga", "old_growth_spruce_taiga", "taiga",
                    "snowy_taiga", "savanna", "savanna_plateau", "windswept_hills", "windswept_gravelly_hills",
                    "windswept_forest", "windswept_savanna", "jungle", "sparse_jungle", "bamboo_jungle",
                    "badlands", "eroded_badlands", "wooded_badlands", "meadow", "cherry_grove", "grove",
                    "snowy_slopes", "frozen_peaks", "jagged_peaks", "stony_peaks", "river", "frozen_river",
                    "beach", "snowy_beach", "stony_shore", "warm_ocean", "lukewarm_ocean", "deep_lukewarm_ocean",
                    "ocean", "deep_ocean", "cold_ocean", "deep_cold_ocean", "frozen_ocean", "deep_frozen_ocean",
                    "mushroom_fields", "dripstone_caves", "lush_caves", "deep_dark", "nether_wastes",
                    "warped_forest", "crimson_forest", "soul_sand_valley", "basalt_deltas", "the_end",
                    "end_highlands", "end_midlands", "small_end_islands", "end_barrens"
                );
            } else if (elemType == Attribute.class) {
                seedMinecraftKeys(
                    "armor", "armor_toughness", "attack_damage", "attack_knockback", "attack_speed",
                    "burning_time", "explosion_knockback_resistance", "fall_damage_multiplier", "flying_speed",
                    "follow_range", "gravity", "jump_strength", "knockback_resistance", "luck",
                    "max_absorption", "max_health", "mining_efficiency", "movement_efficiency",
                    "movement_speed", "oxygen_bonus", "safe_fall_distance", "scale", "sneaking_speed",
                    "spawn_reinforcements", "step_height", "submerged_mining_speed", "sweeping_damage_ratio",
                    "tempt_range", "water_movement_efficiency", "block_break_speed", "block_interaction_range",
                    "entity_interaction_range", "waypoint_transmit_range", "waypoint_receive_range"
                );
            } else if (elemType == DamageType.class) {
                seedMinecraftKeys(
                    "in_fire", "campfire", "lightning_bolt", "on_fire", "lava", "hot_floor", "in_wall",
                    "cramming", "drown", "starve", "cactus", "fall", "ender_pearl", "fly_into_wall",
                    "out_of_world", "generic", "magic", "wither", "dragon_breath", "dry_out",
                    "sweet_berry_bush", "freeze", "stalagmite", "falling_block", "falling_anvil",
                    "falling_stalactite", "sting", "mob_attack", "mob_attack_no_aggro", "player_attack",
                    "arrow", "trident", "mob_projectile", "spit", "wind_charge", "fireworks",
                    "fireball", "unattributed_fireball", "wither_skull", "thrown", "indirect_magic",
                    "thorns", "explosion", "player_explosion", "sonic_boom", "bad_respawn_point",
                    "outside_border", "generic_kill", "mace_smash"
                );
            } else if (elemType == Fluid.class) {
                seedMinecraftKeys("empty", "flowing_water", "water", "flowing_lava", "lava");
            } else if (elemType == GameEvent.class) {
                seedMinecraftKeys(
                    "block_activate", "block_attach", "block_change", "block_close", "block_deactivate",
                    "block_destroy", "block_detach", "block_open", "block_place", "container_close",
                    "container_open", "drink", "eat", "elytra_glide", "entity_damage", "entity_die",
                    "entity_dismount", "entity_interact", "entity_mount", "entity_place", "entity_action",
                    "equip", "explode", "flap", "fluid_pickup", "fluid_place", "hit_ground",
                    "instrument_play", "item_interact_finish", "item_interact_start", "jukebox_play",
                    "jukebox_stop_play", "lightning_strike", "note_block_play", "prime_fuse",
                    "projectile_land", "projectile_shoot", "sculk_sensor_tendrils_clicking", "shear",
                    "shriek", "splash", "step", "swim", "teleport", "unequip", "resonate_1", "resonate_15"
                );
            } else if (elemType == Sound.class) {
                seedMinecraftKeys(
                    "entity.player.hurt", "entity.experience_orb.pickup", "entity.item.pickup",
                    "block.stone.break", "block.stone.place", "block.note_block.pling",
                    "ui.button.click", "entity.ender_dragon.growl", "item.goat_horn.sound.0"
                );
            }
        }

        private void seedMinecraftKeys(String... names) {
            for (String n : names) {
                seededKeys.add(NamespacedKey.minecraft(n));
            }
        }

        private void materializeAll() {
            if (!seededKeys.isEmpty()) {
                for (NamespacedKey nk : seededKeys) {
                    get(nk);
                }
            }
        }

        @Override
        public T get(NamespacedKey key) {
            if (key == null) return null;
            T existing = map.get(key);
            if (existing != null) return existing;
            T synthesized = synthesize(key);
            if (synthesized == null) return null;
            T prev = map.putIfAbsent(key, synthesized);
            return prev != null ? prev : synthesized;
        }

        private T synthesize(NamespacedKey k) {
            if (elemType == Enchantment.class) {
                return (T) new RineRegistryElements.RineEnchantment(k);
            }
            if (elemType == PotionEffectType.class) {
                return (T) new RineRegistryElements.RinePotionEffectType(k);
            }
            if (elemType == GameEvent.class) {
                return (T) new RineRegistryElements.RineGameEvent(k);
            }
            if (elemType == MusicInstrument.class) {
                return (T) new RineRegistryElements.RineMusicInstrument(k);
            }
            if (elemType == StructureType.class) {
                return (T) new RineRegistryElements.RineStructureType(k);
            }
            if (elemType == Structure.class) {
                return (T) new RineRegistryElements.RineStructure(k);
            }
            if (elemType == GameRule.class) {
                return (T) new RineRegistryElements.RineGameRule<>(k);
            }
            if (elemType == ItemType.class) {
                return (T) Proxies.implement(ItemType.Typed.class, new Object() {
                    public NamespacedKey getKey() { return k; }
                    public Key key() { return k; }
                    public Material asMaterial() { return Material.matchMaterial(k.getKey()); }
                    public int getMaxStackSize() {
                        String n = k.getKey();
                        if (n.equals("air")) return 0;
                        if (n.endsWith("_sword") || n.endsWith("_pickaxe") || n.endsWith("_axe")
                            || n.endsWith("_shovel") || n.endsWith("_hoe") || n.endsWith("_helmet")
                            || n.endsWith("_chestplate") || n.endsWith("_leggings") || n.endsWith("_boots")
                            || n.endsWith("_boat") || n.endsWith("_raft") || n.endsWith("_minecart")
                            || n.endsWith("_bed") || n.endsWith("shulker_box") || n.endsWith("_horse_armor")
                            || n.startsWith("music_disc_") || n.endsWith("_bucket")
                            || n.equals("bow") || n.equals("crossbow") || n.equals("trident")
                            || n.equals("shield") || n.equals("elytra") || n.equals("mace")
                            || n.equals("fishing_rod") || n.equals("flint_and_steel") || n.equals("shears")
                            || n.equals("potion") || n.equals("splash_potion") || n.equals("lingering_potion")
                            || n.equals("enchanted_book") || n.equals("writable_book") || n.equals("totem_of_undying")
                            || n.equals("saddle") || n.equals("spyglass") || n.equals("brush") || n.equals("goat_horn")) {
                            return 1;
                        }
                        if (n.equals("ender_pearl") || n.equals("snowball") || n.equals("egg")
                            || n.equals("bucket") || n.equals("armor_stand") || n.equals("honey_bottle")
                            || n.equals("written_book") || n.endsWith("_banner")
                            || n.endsWith("_sign") || n.endsWith("_hanging_sign")) {
                            return 16;
                        }
                        return 64;
                    }
                    public int getMaxDurability() {
                        String n = k.getKey();
                        if (n.startsWith("netherite_")) return 2031;
                        if (n.startsWith("diamond_")) return 1561;
                        if (n.startsWith("iron_")) return 250;
                        if (n.startsWith("stone_")) return 131;
                        if (n.startsWith("wooden_")) return 59;
                        if (n.startsWith("golden_")) return 32;
                        if (n.equals("elytra")) return 432;
                        if (n.equals("bow")) return 384;
                        if (n.equals("crossbow")) return 465;
                        if (n.equals("shield")) return 336;
                        if (n.equals("trident")) return 250;
                        if (n.equals("mace")) return 500;
                        return 0;
                    }
                    public Class<?> getItemMetaClass() {
                        return rine.paper.RineServer.SimpleItemMeta.metaInterfaceFor(asMaterial());
                    }
                    public org.bukkit.inventory.ItemStack createItemStack() { return createItemStack(1); }
                    public org.bukkit.inventory.ItemStack createItemStack(int amount) {
                        return org.bukkit.craftbukkit.inventory.CraftItemStack.asCraftMirror(
                            new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Item.byId(k.toString()), amount)
                        );
                    }
                    public org.bukkit.inventory.ItemStack createItemStack(Consumer<Object> metaConsumer) {
                        return createItemStack(1, metaConsumer);
                    }
                    public org.bukkit.inventory.ItemStack createItemStack(int amount, Consumer<Object> metaConsumer) {
                        org.bukkit.inventory.ItemStack stack = createItemStack(amount);
                        if (metaConsumer != null) {
                            var meta = stack.getItemMeta();
                            if (meta != null) {
                                metaConsumer.accept(meta);
                                stack.setItemMeta(meta);
                            }
                        }
                        return stack;
                    }
                    public String getTranslationKey() { return "item." + k.getNamespace() + "." + k.getKey(); }
                    public String translationKey() { return getTranslationKey(); }
                    @Override public String toString() { return k.toString(); }
                });
            }
            if (elemType == BlockType.class) {
                return (T) Proxies.implement(BlockType.Typed.class, new Object() {
                    public NamespacedKey getKey() { return k; }
                    public Key key() { return k; }
                    public Material asMaterial() { return Material.matchMaterial(k.getKey()); }
                    public Class<?> getBlockDataClass() { return org.bukkit.block.data.BlockData.class; }
                    public org.bukkit.block.data.BlockData createBlockData() {
                        Material m = asMaterial();
                        return rine.paper.RineBlockData.of(m != null ? m : Material.AIR);
                    }
                    public org.bukkit.block.data.BlockData createBlockData(String data) {
                        Material m = asMaterial();
                        return rine.paper.RineBlockData.of(m != null ? m : Material.AIR, data);
                    }
                    public org.bukkit.block.data.BlockData createBlockData(Consumer<Object> c) {
                        var bd = createBlockData();
                        if (c != null) c.accept(bd);
                        return bd;
                    }
                    public Collection<org.bukkit.block.data.BlockData> createBlockDataStates() {
                        return List.of(createBlockData());
                    }
                    public String getTranslationKey() { return "block." + k.getNamespace() + "." + k.getKey(); }
                    public String translationKey() { return getTranslationKey(); }
                    @Override public String toString() { return k.toString(); }
                });
            }
            if (elemType == MenuType.class) {
                return (T) Proxies.implement(MenuType.Typed.class, new Object() {
                    public NamespacedKey getKey() { return k; }
                    public Key key() { return k; }
                    @Override public String toString() { return k.toString(); }
                });
            }
            if (elemType == MemoryKey.class) {
                return null;
            }
            if (elemType != null && elemType.isInterface()) {
                return (T) Proxies.implement((Class<T>) elemType, new Object() {
                    public NamespacedKey getKey() { return k; }
                    public Key key() { return k; }
                    public String name() { return k.getKey().toUpperCase().replace('.', '_'); }
                    public String getTranslationKey() { return k.getNamespace() + "." + k.getKey(); }
                    public String translationKey() { return k.getNamespace() + "." + k.getKey(); }
                    @Override public String toString() { return k.toString(); }
                });
            }
            return null;
        }

        @Override
        public T get(Key key) {
            if (key == null) return null;
            if (key instanceof NamespacedKey nk) return get(nk);
            return get(new NamespacedKey(key.namespace(), key.value()));
        }

        @Override
        public T get(TypedKey<T> key) {
            return key == null ? null : get(key.key());
        }

        @Override
        public T getOrThrow(NamespacedKey key) {
            T val = get(key);
            if (val == null) throw new NoSuchElementException("No registry entry for " + key);
            return val;
        }

        @Override
        public T getOrThrow(Key key) {
            T val = get(key);
            if (val == null) throw new NoSuchElementException("No registry entry for " + key);
            return val;
        }

        @Override
        public T getOrThrow(TypedKey<T> key) {
            T val = get(key);
            if (val == null) throw new NoSuchElementException("No registry entry for " + key);
            return val;
        }

        @Override
        public NamespacedKey getKey(T value) {
            return value == null ? null : value.getKey();
        }

        @Override
        public NamespacedKey getKeyOrThrow(T value) {
            NamespacedKey k = getKey(value);
            if (k == null) throw new NoSuchElementException("No key for " + value);
            return k;
        }

        @Override
        public T match(String input) {
            if (input == null || input.isBlank()) return null;
            NamespacedKey nk = NamespacedKey.fromString(input.trim().toLowerCase());
            return nk != null ? get(nk) : null;
        }

        @Override
        public boolean hasTag(TagKey<T> key) { return false; }

        @Override
        public io.papermc.paper.registry.tag.Tag<T> getTag(TagKey<T> key) {
            if (key == null) throw new IllegalArgumentException("TagKey cannot be null");
            return new RineRegistryElements.RinePaperTag<>(key, Collections.emptyList());
        }

        @Override
        public Collection<T> getTagValues(TagKey<T> key) {
            return Collections.emptyList();
        }

        @Override
        public Collection<io.papermc.paper.registry.tag.Tag<T>> getTags() {
            return Collections.emptyList();
        }

        @Override
        public Iterator<T> iterator() {
            materializeAll();
            return Collections.unmodifiableCollection(map.values()).iterator();
        }

        @Override
        public Stream<T> stream() {
            materializeAll();
            return map.values().stream();
        }

        @Override
        public Stream<NamespacedKey> keyStream() {
            if (seededKeys.isEmpty()) return map.keySet().stream();
            java.util.Set<NamespacedKey> all = new java.util.LinkedHashSet<>(seededKeys);
            all.addAll(map.keySet());
            return all.stream();
        }

        @Override
        public int size() {
            materializeAll();
            return map.size();
        }
    }
}
