package net.minecraft.world.effect;

import net.minecraft.core.Holder;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;

/** Vanilla 26.3 `net.minecraft.world.effect.MobEffects`. */
public final class MobEffects {
    private static final ResourceKey<net.minecraft.core.Registry<MobEffect>> REGISTRY =
        ResourceKey.createRegistryKey(Identifier.withDefaultNamespace("mob_effect"));

    public static final Holder<MobEffect> SPEED = register("speed", 0);
    public static final Holder<MobEffect> SLOWNESS = register("slowness", 1);
    public static final Holder<MobEffect> HASTE = register("haste", 2);
    public static final Holder<MobEffect> MINING_FATIGUE = register("mining_fatigue", 3);
    public static final Holder<MobEffect> STRENGTH = register("strength", 4);
    public static final Holder<MobEffect> INSTANT_HEALTH = register("instant_health", 5);
    public static final Holder<MobEffect> INSTANT_DAMAGE = register("instant_damage", 6);
    public static final Holder<MobEffect> JUMP_BOOST = register("jump_boost", 7);
    public static final Holder<MobEffect> NAUSEA = register("nausea", 8);
    public static final Holder<MobEffect> REGENERATION = register("regeneration", 9);
    public static final Holder<MobEffect> RESISTANCE = register("resistance", 10);
    public static final Holder<MobEffect> FIRE_RESISTANCE = register("fire_resistance", 11);
    public static final Holder<MobEffect> WATER_BREATHING = register("water_breathing", 12);
    public static final Holder<MobEffect> INVISIBILITY = register("invisibility", 13);
    public static final Holder<MobEffect> BLINDNESS = register("blindness", 14);
    public static final Holder<MobEffect> NIGHT_VISION = register("night_vision", 15);
    public static final Holder<MobEffect> HUNGER = register("hunger", 16);
    public static final Holder<MobEffect> WEAKNESS = register("weakness", 17);
    public static final Holder<MobEffect> POISON = register("poison", 18);
    public static final Holder<MobEffect> WITHER = register("wither", 19);
    public static final Holder<MobEffect> GLOWING = register("glowing", 23);

    private static Holder<MobEffect> register(String name, int id) {
        return new Holder.Reference<>(
            ResourceKey.create(REGISTRY, Identifier.withDefaultNamespace(name)),
            new MobEffect("minecraft:" + name, id)
        );
    }

    private MobEffects() {}
}
