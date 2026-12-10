package org.bukkit.enchantments;

import org.bukkit.NamespacedKey;

public final class Enchantment {
    public static final Enchantment SHARPNESS = new Enchantment("sharpness");
    public static final Enchantment SMITE = new Enchantment("smite");
    public static final Enchantment PROTECTION = new Enchantment("protection");
    public static final Enchantment EFFICIENCY = new Enchantment("efficiency");
    public static final Enchantment UNBREAKING = new Enchantment("unbreaking");
    public static final Enchantment FORTUNE = new Enchantment("fortune");
    public static final Enchantment SILK_TOUCH = new Enchantment("silk_touch");
    public static final Enchantment MENDING = new Enchantment("mending");
    public static final Enchantment LOOTING = new Enchantment("looting");
    public static final Enchantment FIRE_ASPECT = new Enchantment("fire_aspect");
    public static final Enchantment KNOCKBACK = new Enchantment("knockback");
    public static final Enchantment POWER = new Enchantment("power");
    public static final Enchantment INFINITY = new Enchantment("infinity");

    private final NamespacedKey key;
    public Enchantment(String key) { this.key = NamespacedKey.minecraft(key); }
    public NamespacedKey getKey() { return key; }
    public String getName() { return key.getKey().toUpperCase(); }
}
