package rine.paper.spi;

import io.papermc.paper.enchantments.EnchantmentRarity;
import io.papermc.paper.registry.RegistryKey;
import io.papermc.paper.registry.TypedKey;
import io.papermc.paper.registry.set.RegistryKeySet;
import io.papermc.paper.registry.tag.TagKey;
import net.kyori.adventure.key.Key;
import net.kyori.adventure.text.Component;
import org.bukkit.Color;
import org.bukkit.GameEvent;
import org.bukkit.GameRule;
import org.bukkit.Keyed;
import org.bukkit.Material;
import org.bukkit.MusicInstrument;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.Sound;
import org.bukkit.Tag;
import org.bukkit.attribute.Attribute;
import org.bukkit.attribute.AttributeModifier;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.enchantments.EnchantmentTarget;
import org.bukkit.entity.EntityCategory;
import org.bukkit.entity.EntityType;
import org.bukkit.generator.structure.Structure;
import org.bukkit.generator.structure.StructureType;
import org.bukkit.inventory.EquipmentSlotGroup;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.ItemType;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;
import org.bukkit.potion.PotionEffectTypeCategory;

import java.util.Collection;
import java.util.Collections;
import java.util.Iterator;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Concrete implementations of Paper 26.3 abstract registry element classes (`Enchantment`,
 * `PotionEffectType`, `GameEvent`, `MusicInstrument`, `Structure`, `StructureType`, `GameRule`),
 * `RegistryKeySet` / `io.papermc.paper.registry.tag.Tag`, and `org.bukkit.Tag` sets.
 */
@SuppressWarnings({"deprecation", "removal"})
public final class RineRegistryElements {
    private RineRegistryElements() {}

    public static class RineRegistryKeySet<T extends Keyed> implements RegistryKeySet<T> {
        private final RegistryKey<T> registryKey;
        private final List<TypedKey<T>> keys;

        public RineRegistryKeySet(RegistryKey<T> registryKey, List<TypedKey<T>> keys) {
            this.registryKey = registryKey;
            this.keys = keys == null ? Collections.emptyList() : List.copyOf(keys);
        }

        @Override public RegistryKey<T> registryKey() { return registryKey; }
        @Override public int size() { return keys.size(); }
        @Override public boolean isEmpty() { return keys.isEmpty(); }
        @Override public Collection<TypedKey<T>> values() { return keys; }
        @Override public boolean contains(TypedKey<T> valueKey) { return keys.contains(valueKey); }

        @Override
        public Collection<T> resolve(Registry<T> registry) {
            if (keys.isEmpty() || registry == null) return Collections.emptyList();
            List<T> out = new java.util.ArrayList<>(keys.size());
            for (TypedKey<T> tk : keys) {
                T val = registry.get(tk.key());
                if (val != null) out.add(val);
            }
            return Collections.unmodifiableList(out);
        }

        @Override public Iterator<TypedKey<T>> iterator() { return keys.iterator(); }
    }

    public static final class RinePaperTag<T extends Keyed> extends RineRegistryKeySet<T>
        implements io.papermc.paper.registry.tag.Tag<T> {
        private final TagKey<T> tagKey;

        public RinePaperTag(TagKey<T> tagKey, List<TypedKey<T>> keys) {
            super(tagKey.registryKey(), keys);
            this.tagKey = tagKey;
        }

        @Override public TagKey<T> tagKey() { return tagKey; }
    }

    public static final class RineEnchantment extends Enchantment {
        private static final Map<String, Integer> MAX_LEVELS = Map.ofEntries(
            Map.entry("protection", 4), Map.entry("fire_protection", 4), Map.entry("feather_falling", 4),
            Map.entry("blast_protection", 4), Map.entry("projectile_protection", 4), Map.entry("respiration", 3),
            Map.entry("thorns", 3), Map.entry("depth_strider", 3), Map.entry("frost_walker", 2),
            Map.entry("sharpness", 5), Map.entry("smite", 5), Map.entry("bane_of_arthropods", 5),
            Map.entry("knockback", 2), Map.entry("fire_aspect", 2), Map.entry("looting", 3),
            Map.entry("sweeping_edge", 3), Map.entry("efficiency", 5), Map.entry("unbreaking", 3),
            Map.entry("fortune", 3), Map.entry("power", 5), Map.entry("punch", 2),
            Map.entry("lure", 3), Map.entry("luck_of_the_sea", 3), Map.entry("loyalty", 3),
            Map.entry("impaling", 5), Map.entry("riptide", 3), Map.entry("quick_charge", 3),
            Map.entry("piercing", 4), Map.entry("density", 5), Map.entry("breach", 4),
            Map.entry("wind_burst", 3), Map.entry("soul_speed", 3), Map.entry("swift_sneak", 3),
            Map.entry("lunge", 3)
        );
        private static final Set<String> TREASURE = Set.of(
            "frost_walker", "mending", "binding_curse", "vanishing_curse", "soul_speed", "swift_sneak", "wind_burst"
        );
        private static final Set<String> CURSED = Set.of("binding_curse", "vanishing_curse");

        private final NamespacedKey key;

        public RineEnchantment(NamespacedKey key) {
            this.key = key;
        }

        @Override public NamespacedKey getKey() { return key; }
        @Override public Key key() { return key; }
        @Override public String getName() { return key.getKey().toUpperCase(); }
        @Override public int getMaxLevel() { return MAX_LEVELS.getOrDefault(key.getKey(), 1); }
        @Override public int getStartLevel() { return 1; }
        @Override public EnchantmentTarget getItemTarget() { return EnchantmentTarget.ALL; }
        @Override public boolean isTreasure() { return TREASURE.contains(key.getKey()); }
        @Override public boolean isCursed() { return CURSED.contains(key.getKey()); }
        @Override public boolean conflictsWith(Enchantment other) { return false; }
        @Override public boolean canEnchantItem(ItemStack item) { return item != null && !item.isEmpty(); }
        @Override public Component displayName(int level) {
            return Component.translatable(translationKey()).append(Component.text(" " + level));
        }
        @Override public boolean isTradeable() { return !isTreasure(); }
        @Override public boolean isDiscoverable() { return true; }
        @Override public int getMinModifiedCost(int level) { return 1 + (level - 1) * 10; }
        @Override public int getMaxModifiedCost(int level) { return getMinModifiedCost(level) + 15; }
        @Override public int getAnvilCost() { return 2; }
        @Override public EnchantmentRarity getRarity() { return isTreasure() ? EnchantmentRarity.RARE : EnchantmentRarity.COMMON; }
        @Override public float getDamageIncrease(int level, EntityCategory entityCategory) { return 0.0f; }
        @Override public float getDamageIncrease(int level, EntityType entityType) { return 0.0f; }
        @Override public Set<EquipmentSlotGroup> getActiveSlotGroups() { return Set.of(EquipmentSlotGroup.ANY); }
        @Override public Component description() { return Component.translatable(translationKey()); }
        @Override public RegistryKeySet<ItemType> getSupportedItems() {
            return new RineRegistryKeySet<>(RegistryKey.ITEM, Collections.emptyList());
        }
        @Override public RegistryKeySet<ItemType> getPrimaryItems() {
            return new RineRegistryKeySet<>(RegistryKey.ITEM, Collections.emptyList());
        }
        @Override public int getWeight() { return 5; }
        @Override public RegistryKeySet<Enchantment> getExclusiveWith() {
            return new RineRegistryKeySet<>(RegistryKey.ENCHANTMENT, Collections.emptyList());
        }
        @Override public String translationKey() {
            return "enchantment." + key.getNamespace() + "." + key.getKey();
        }
        @Override public String getTranslationKey() { return translationKey(); }
        @Override public boolean equals(Object o) { return o instanceof RineEnchantment e && key.equals(e.key); }
        @Override public int hashCode() { return key.hashCode(); }
        @Override public String toString() { return "RineEnchantment[" + key + "]"; }
    }

    public static final class RinePotionEffectType extends PotionEffectType {
        private static final Map<String, Integer> VANILLA_IDS = Map.ofEntries(
            Map.entry("speed", 1), Map.entry("slowness", 2), Map.entry("haste", 3), Map.entry("mining_fatigue", 4),
            Map.entry("strength", 5), Map.entry("instant_health", 6), Map.entry("instant_damage", 7),
            Map.entry("jump_boost", 8), Map.entry("nausea", 9), Map.entry("regeneration", 10),
            Map.entry("resistance", 11), Map.entry("fire_resistance", 12), Map.entry("water_breathing", 13),
            Map.entry("invisibility", 14), Map.entry("blindness", 15), Map.entry("night_vision", 16),
            Map.entry("hunger", 17), Map.entry("weakness", 18), Map.entry("poison", 19), Map.entry("wither", 20),
            Map.entry("health_boost", 21), Map.entry("absorption", 22), Map.entry("saturation", 23),
            Map.entry("glowing", 24), Map.entry("levitation", 25), Map.entry("luck", 26), Map.entry("unluck", 27),
            Map.entry("slow_falling", 28), Map.entry("conduit_power", 29), Map.entry("dolphins_grace", 30),
            Map.entry("bad_omen", 31), Map.entry("hero_of_the_village", 32), Map.entry("darkness", 33),
            Map.entry("trial_omen", 34), Map.entry("raid_omen", 35), Map.entry("wind_charged", 36),
            Map.entry("weaving", 37), Map.entry("oozing", 38), Map.entry("infested", 39),
            Map.entry("breath_of_the_nautilus", 40)
        );
        private static final Set<String> INSTANT = Set.of("instant_health", "instant_damage", "saturation");
        private static final Set<String> HARMFUL = Set.of(
            "slowness", "mining_fatigue", "instant_damage", "nausea", "blindness", "hunger", "weakness",
            "poison", "wither", "levitation", "unluck", "darkness", "bad_omen", "trial_omen", "raid_omen",
            "wind_charged", "weaving", "oozing", "infested"
        );

        private final NamespacedKey key;
        private final int id;

        public RinePotionEffectType(NamespacedKey key) {
            this.key = key;
            this.id = VANILLA_IDS.getOrDefault(key.getKey(), Math.abs(key.getKey().hashCode()) % 1000 + 100);
        }

        @Override public NamespacedKey getKey() { return key; }
        @Override public Key key() { return key; }
        @Override public PotionEffect createEffect(int duration, int amplifier) {
            return new PotionEffect(this, duration, amplifier);
        }
        @Override public boolean isInstant() { return INSTANT.contains(key.getKey()); }
        @Override public PotionEffectTypeCategory getCategory() {
            return HARMFUL.contains(key.getKey()) ? PotionEffectTypeCategory.HARMFUL : PotionEffectTypeCategory.BENEFICIAL;
        }
        @Override public Color getColor() { return Color.fromRGB(0x385DC6); }
        @Override public double getDurationModifier() { return 1.0; }
        @Override public int getId() { return id; }
        @Override public String getName() { return key.getKey().toUpperCase(); }
        @Override public Map<Attribute, AttributeModifier> getEffectAttributes() { return Collections.emptyMap(); }
        @Override public double getAttributeModifierAmount(Attribute attribute, int effectAmplifier) { return 0.0; }
        @Override public Category getEffectCategory() {
            return HARMFUL.contains(key.getKey()) ? Category.HARMFUL : Category.BENEFICIAL;
        }
        @Override public String translationKey() { return "effect." + key.getNamespace() + "." + key.getKey(); }
        @Override public String getTranslationKey() { return translationKey(); }
        @Override public boolean equals(Object o) { return o instanceof RinePotionEffectType p && key.equals(p.key); }
        @Override public int hashCode() { return key.hashCode(); }
        @Override public String toString() { return "RinePotionEffectType[" + key + "]"; }
    }

    public static final class RineGameEvent extends GameEvent {
        private final NamespacedKey key;
        public RineGameEvent(NamespacedKey key) { this.key = key; }
        @Override public NamespacedKey getKey() { return key; }
        @Override public Key key() { return key; }
        @Override public int getRange() { return 16; }
        @Override public int getVibrationLevel() { return 1; }
        @Override public boolean equals(Object o) { return o instanceof RineGameEvent g && key.equals(g.key); }
        @Override public int hashCode() { return key.hashCode(); }
        @Override public String toString() { return "RineGameEvent[" + key + "]"; }
    }

    public static final class RineMusicInstrument extends MusicInstrument {
        private final NamespacedKey key;
        public RineMusicInstrument(NamespacedKey key) { this.key = key; }
        @Override public float getDuration() { return 7.0f; }
        @Override public float getRange() { return 256.0f; }
        @Override public Component description() { return Component.translatable(translationKey()); }
        @Override public Sound getSound() { return Sound.ITEM_GOAT_HORN_SOUND_0; }
        @Override public NamespacedKey getKey() { return key; }
        @Override public Key key() { return key; }
        @Override public String translationKey() { return "instrument." + key.getNamespace() + "." + key.getKey(); }
        @Override public boolean equals(Object o) { return o instanceof RineMusicInstrument m && key.equals(m.key); }
        @Override public int hashCode() { return key.hashCode(); }
        @Override public String toString() { return "RineMusicInstrument[" + key + "]"; }
    }

    public static final class RineStructureType extends StructureType {
        private final NamespacedKey key;
        public RineStructureType(NamespacedKey key) { this.key = key; }
        @Override public NamespacedKey getKey() { return key; }
        @Override public Key key() { return key; }
        @Override public boolean equals(Object o) { return o instanceof RineStructureType s && key.equals(s.key); }
        @Override public int hashCode() { return key.hashCode(); }
        @Override public String toString() { return "RineStructureType[" + key + "]"; }
    }

    public static final class RineStructure extends Structure {
        private final NamespacedKey key;
        public RineStructure(NamespacedKey key) { this.key = key; }
        @Override public StructureType getStructureType() { return StructureType.JIGSAW; }
        @Override public NamespacedKey getKey() { return key; }
        @Override public Key key() { return key; }
        @Override public boolean equals(Object o) { return o instanceof RineStructure s && key.equals(s.key); }
        @Override public int hashCode() { return key.hashCode(); }
        @Override public String toString() { return "RineStructure[" + key + "]"; }
    }

    public static final class RineGameRule<T> extends GameRule<T> {
        private static final Map<String, Integer> INT_DEFAULTS = Map.ofEntries(
            Map.entry("random_tick_speed", 3), Map.entry("randomtickspeed", 3),
            Map.entry("spawn_radius", 10), Map.entry("spawnradius", 10),
            Map.entry("max_entity_cramming", 24), Map.entry("maxentitycramming", 24),
            Map.entry("max_command_chain_length", 65536), Map.entry("maxcommandchainlength", 65536),
            Map.entry("max_command_fork_count", 65536), Map.entry("maxcommandforkcount", 65536),
            Map.entry("command_modification_block_limit", 32768), Map.entry("commandmodificationblocklimit", 32768),
            Map.entry("players_sleeping_percentage", 100), Map.entry("playerssleepingpercentage", 100),
            Map.entry("snow_accumulation_height", 1), Map.entry("snowaccumulationheight", 1),
            Map.entry("players_nether_portal_default_delay", 80), Map.entry("playersnetherportaldefaultdelay", 80),
            Map.entry("players_nether_portal_creative_delay", 0), Map.entry("playersnetherportalcreativedelay", 0),
            Map.entry("minecart_max_speed", 8), Map.entry("minecartmaxspeed", 8)
        );

        private final NamespacedKey key;
        private final Class<T> type;
        private final T defaultValue;

        @SuppressWarnings("unchecked")
        public RineGameRule(NamespacedKey key) {
            this.key = key;
            String k = key.getKey().toLowerCase();
            Integer intDef = INT_DEFAULTS.get(k);
            if (intDef != null) {
                this.type = (Class<T>) Integer.class;
                this.defaultValue = (T) intDef;
            } else {
                this.type = (Class<T>) Boolean.class;
                this.defaultValue = (T) Boolean.TRUE;
            }
        }

        @Override public String getName() { return key.getKey(); }
        @Override public Class<T> getType() { return type; }
        @Override public T getDefaultValue() { return defaultValue; }
        @Override public NamespacedKey getKey() { return key; }
        @Override public Key key() { return key; }
        @Override public String translationKey() { return "gamerule." + key.getKey(); }
        @Override public boolean equals(Object o) { return o instanceof RineGameRule<?> g && key.equals(g.key); }
        @Override public int hashCode() { return key.hashCode(); }
        @Override public String toString() { return "RineGameRule[" + key + "]"; }
    }

    public static final class RineBukkitTag<T extends Keyed> implements Tag<T> {
        private final NamespacedKey key;
        private final Set<T> values;

        public RineBukkitTag(NamespacedKey key, Set<T> values) {
            this.key = key;
            this.values = Collections.unmodifiableSet(values);
        }

        @Override public boolean isTagged(T item) { return item != null && values.contains(item); }
        @Override public Set<T> getValues() { return values; }
        @Override public NamespacedKey getKey() { return key; }
        @Override public Key key() { return key; }
    }

    private static final Map<String, Tag<?>> TAG_CACHE = new ConcurrentHashMap<>();
    private static volatile Map<String, Set<Material>> MATERIAL_TAG_CACHE;

    @SuppressWarnings("unchecked")
    public static <T extends Keyed> Tag<T> getTag(String registry, NamespacedKey tag, Class<T> clazz) {
        if (tag == null) return null;
        String cacheKey = (registry == null ? "" : registry) + "|" + tag + "|" + (clazz == null ? "" : clazz.getName());
        return (Tag<T>) TAG_CACHE.computeIfAbsent(cacheKey, k -> {
            if (clazz == Material.class) {
                Set<Material> mats = buildMaterialTagSets().getOrDefault(tag.getKey(), Collections.emptySet());
                return new RineBukkitTag<>(tag, mats);
            }
            return new RineBukkitTag<>(tag, Collections.emptySet());
        });
    }

    @SuppressWarnings("unchecked")
    public static <T extends Keyed> Iterable<Tag<T>> getTags(String registry, Class<T> clazz) {
        if (clazz == Material.class) {
            List<Tag<T>> out = new java.util.ArrayList<>();
            for (var e : buildMaterialTagSets().entrySet()) {
                out.add((Tag<T>) getTag(registry, NamespacedKey.minecraft(e.getKey()), Material.class));
            }
            return Collections.unmodifiableList(out);
        }
        return Collections.emptyList();
    }

    private static Map<String, Set<Material>> buildMaterialTagSets() {
        Map<String, Set<Material>> cached = MATERIAL_TAG_CACHE;
        if (cached != null) return cached;

        Map<String, Set<Material>> map = new ConcurrentHashMap<>();
        Set<Material> oakLogs = matSet("OAK_LOG", "OAK_WOOD", "STRIPPED_OAK_LOG", "STRIPPED_OAK_WOOD");
        Set<Material> birchLogs = matSet("BIRCH_LOG", "BIRCH_WOOD", "STRIPPED_BIRCH_LOG", "STRIPPED_BIRCH_WOOD");
        Set<Material> spruceLogs = matSet("SPRUCE_LOG", "SPRUCE_WOOD", "STRIPPED_SPRUCE_LOG", "STRIPPED_SPRUCE_WOOD");
        Set<Material> jungleLogs = matSet("JUNGLE_LOG", "JUNGLE_WOOD", "STRIPPED_JUNGLE_LOG", "STRIPPED_JUNGLE_WOOD");
        Set<Material> acaciaLogs = matSet("ACACIA_LOG", "ACACIA_WOOD", "STRIPPED_ACACIA_LOG", "STRIPPED_ACACIA_WOOD");
        Set<Material> darkOakLogs = matSet("DARK_OAK_LOG", "DARK_OAK_WOOD", "STRIPPED_DARK_OAK_LOG", "STRIPPED_DARK_OAK_WOOD");
        Set<Material> mangroveLogs = matSet("MANGROVE_LOG", "MANGROVE_WOOD", "STRIPPED_MANGROVE_LOG", "STRIPPED_MANGROVE_WOOD");
        Set<Material> cherryLogs = matSet("CHERRY_LOG", "CHERRY_WOOD", "STRIPPED_CHERRY_LOG", "STRIPPED_CHERRY_WOOD");
        Set<Material> paleOakLogs = matSet("PALE_OAK_LOG", "PALE_OAK_WOOD", "STRIPPED_PALE_OAK_LOG", "STRIPPED_PALE_OAK_WOOD");
        Set<Material> crimsonStems = matSet("CRIMSON_STEM", "CRIMSON_HYPHAE", "STRIPPED_CRIMSON_STEM", "STRIPPED_CRIMSON_HYPHAE");
        Set<Material> warpedStems = matSet("WARPED_STEM", "WARPED_HYPHAE", "STRIPPED_WARPED_STEM", "STRIPPED_WARPED_HYPHAE");

        Set<Material> logsThatBurn = new LinkedHashSet<>();
        logsThatBurn.addAll(oakLogs);
        logsThatBurn.addAll(birchLogs);
        logsThatBurn.addAll(spruceLogs);
        logsThatBurn.addAll(jungleLogs);
        logsThatBurn.addAll(acaciaLogs);
        logsThatBurn.addAll(darkOakLogs);
        logsThatBurn.addAll(mangroveLogs);
        logsThatBurn.addAll(cherryLogs);
        logsThatBurn.addAll(paleOakLogs);

        Set<Material> allLogs = new LinkedHashSet<>(logsThatBurn);
        allLogs.addAll(crimsonStems);
        allLogs.addAll(warpedStems);

        map.put("oak_logs", oakLogs);
        map.put("birch_logs", birchLogs);
        map.put("spruce_logs", spruceLogs);
        map.put("jungle_logs", jungleLogs);
        map.put("acacia_logs", acaciaLogs);
        map.put("dark_oak_logs", darkOakLogs);
        map.put("mangrove_logs", mangroveLogs);
        map.put("cherry_logs", cherryLogs);
        map.put("pale_oak_logs", paleOakLogs);
        map.put("crimson_stems", crimsonStems);
        map.put("warped_stems", warpedStems);
        map.put("logs_that_burn", Collections.unmodifiableSet(logsThatBurn));
        map.put("logs", Collections.unmodifiableSet(allLogs));
        map.put("air", matSet("AIR", "VOID_AIR", "CAVE_AIR"));
        map.put("coal_ores", matSet("COAL_ORE", "DEEPSLATE_COAL_ORE"));
        map.put("iron_ores", matSet("IRON_ORE", "DEEPSLATE_IRON_ORE"));
        map.put("gold_ores", matSet("GOLD_ORE", "DEEPSLATE_GOLD_ORE", "NETHER_GOLD_ORE"));
        map.put("diamond_ores", matSet("DIAMOND_ORE", "DEEPSLATE_DIAMOND_ORE"));
        map.put("copper_ores", matSet("COPPER_ORE", "DEEPSLATE_COPPER_ORE"));
        map.put("emerald_ores", matSet("EMERALD_ORE", "DEEPSLATE_EMERALD_ORE"));
        map.put("lapis_ores", matSet("LAPIS_ORE", "DEEPSLATE_LAPIS_ORE"));
        map.put("redstone_ores", matSet("REDSTONE_ORE", "DEEPSLATE_REDSTONE_ORE"));
        map.put("dirt", matSet("DIRT", "GRASS_BLOCK", "PODZOL", "COARSE_DIRT", "MYCELIUM", "ROOTED_DIRT", "MOSS_BLOCK", "MUD", "MUDDY_MANGROVE_ROOTS"));
        map.put("sand", matSet("SAND", "RED_SAND", "SUSPICIOUS_SAND"));
        map.put("needs_stone_tool", matSet("IRON_BLOCK", "RAW_IRON_BLOCK", "IRON_ORE", "DEEPSLATE_IRON_ORE", "LAPIS_BLOCK", "LAPIS_ORE", "DEEPSLATE_LAPIS_ORE", "COPPER_BLOCK", "COPPER_ORE", "DEEPSLATE_COPPER_ORE"));
        map.put("needs_iron_tool", matSet("DIAMOND_BLOCK", "DIAMOND_ORE", "DEEPSLATE_DIAMOND_ORE", "EMERALD_ORE", "DEEPSLATE_EMERALD_ORE", "EMERALD_BLOCK", "GOLD_BLOCK", "RAW_GOLD_BLOCK", "GOLD_ORE", "DEEPSLATE_GOLD_ORE", "REDSTONE_ORE", "DEEPSLATE_REDSTONE_ORE"));
        map.put("needs_diamond_tool", matSet("OBSIDIAN", "CRYING_OBSIDIAN", "NETHERITE_BLOCK", "RESPAWN_ANCHOR", "ANCIENT_DEBRIS"));
        map.put("arrows", matSet("ARROW", "TIPPED_ARROW", "SPECTRAL_ARROW"));

        Set<Material> planks = new LinkedHashSet<>();
        Set<Material> wool = new LinkedHashSet<>();
        Set<Material> leaves = new LinkedHashSet<>();
        Set<Material> slabs = new LinkedHashSet<>();
        Set<Material> stairs = new LinkedHashSet<>();
        Set<Material> swords = new LinkedHashSet<>();
        Set<Material> pickaxes = new LinkedHashSet<>();
        Set<Material> axes = new LinkedHashSet<>();
        Set<Material> shovels = new LinkedHashSet<>();
        Set<Material> hoes = new LinkedHashSet<>();
        Set<Material> mineablePickaxe = new LinkedHashSet<>();
        Set<Material> mineableAxe = new LinkedHashSet<>(allLogs);
        Set<Material> mineableShovel = new LinkedHashSet<>(map.get("dirt"));
        mineableShovel.addAll(map.get("sand"));

        for (Material m : Material.values()) {
            if (m.isLegacy()) continue;
            String n = m.name();
            if (n.endsWith("_PLANKS")) { planks.add(m); mineableAxe.add(m); }
            else if (n.endsWith("_WOOL")) wool.add(m);
            else if (n.endsWith("_LEAVES")) leaves.add(m);
            else if (n.endsWith("_SLAB")) slabs.add(m);
            else if (n.endsWith("_STAIRS")) stairs.add(m);
            else if (n.endsWith("_SWORD")) swords.add(m);
            else if (n.endsWith("_PICKAXE")) pickaxes.add(m);
            else if (n.endsWith("_AXE")) axes.add(m);
            else if (n.endsWith("_SHOVEL")) shovels.add(m);
            else if (n.endsWith("_HOE")) hoes.add(m);
            if (n.contains("STONE") || n.contains("ORE") || n.contains("BRICK") || n.contains("IRON")
                || n.contains("GOLD") || n.contains("DIAMOND") || n.contains("EMERALD") || n.contains("COPPER")
                || n.contains("OBSIDIAN") || n.contains("NETHERITE") || n.contains("DEEPSLATE") || n.contains("BASALT")) {
                if (m.isBlock()) mineablePickaxe.add(m);
            }
        }
        map.put("planks", Collections.unmodifiableSet(planks));
        map.put("wool", Collections.unmodifiableSet(wool));
        map.put("leaves", Collections.unmodifiableSet(leaves));
        map.put("slabs", Collections.unmodifiableSet(slabs));
        map.put("stairs", Collections.unmodifiableSet(stairs));
        map.put("swords", Collections.unmodifiableSet(swords));
        map.put("pickaxes", Collections.unmodifiableSet(pickaxes));
        map.put("axes", Collections.unmodifiableSet(axes));
        map.put("shovels", Collections.unmodifiableSet(shovels));
        map.put("hoes", Collections.unmodifiableSet(hoes));
        map.put("mineable/pickaxe", Collections.unmodifiableSet(mineablePickaxe));
        map.put("mineable/axe", Collections.unmodifiableSet(mineableAxe));
        map.put("mineable/shovel", Collections.unmodifiableSet(mineableShovel));
        map.put("mineable/hoe", Collections.unmodifiableSet(leaves));

        MATERIAL_TAG_CACHE = map;
        return map;
    }

    private static Set<Material> matSet(String... names) {
        Set<Material> s = new LinkedHashSet<>();
        for (String n : names) {
            Material m = Material.matchMaterial(n);
            if (m != null) s.add(m);
        }
        return Collections.unmodifiableSet(s);
    }
}
