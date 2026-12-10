package org.bukkit.potion;

import org.bukkit.NamespacedKey;

public final class PotionEffectType {
    public static final PotionEffectType SPEED = new PotionEffectType("speed");
    public static final PotionEffectType SLOWNESS = new PotionEffectType("slowness");
    public static final PotionEffectType HASTE = new PotionEffectType("haste");
    public static final PotionEffectType STRENGTH = new PotionEffectType("strength");
    public static final PotionEffectType REGENERATION = new PotionEffectType("regeneration");
    public static final PotionEffectType RESISTANCE = new PotionEffectType("resistance");
    public static final PotionEffectType FIRE_RESISTANCE = new PotionEffectType("fire_resistance");
    public static final PotionEffectType WATER_BREATHING = new PotionEffectType("water_breathing");
    public static final PotionEffectType INVISIBILITY = new PotionEffectType("invisibility");
    public static final PotionEffectType NIGHT_VISION = new PotionEffectType("night_vision");
    public static final PotionEffectType POISON = new PotionEffectType("poison");
    public static final PotionEffectType WITHER = new PotionEffectType("wither");

    private final NamespacedKey key;
    public PotionEffectType(String key) { this.key = NamespacedKey.minecraft(key); }
    public NamespacedKey getKey() { return key; }
}
