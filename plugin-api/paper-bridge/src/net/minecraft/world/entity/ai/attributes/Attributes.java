package net.minecraft.world.entity.ai.attributes;

import net.minecraft.core.Holder;
import net.minecraft.core.Registry;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.attributes.Attributes` with exact 26.3 registry IDs. */
public final class Attributes {
    private static final ResourceKey<Registry<Attribute>> REGISTRY =
        ResourceKey.createRegistryKey(Identifier.withDefaultNamespace("attribute"));

    public static final Holder<Attribute> ARMOR = reg("armor", 0.0, 1);
    public static final Holder<Attribute> ARMOR_TOUGHNESS = reg("armor_toughness", 0.0, 2);
    public static final Holder<Attribute> ATTACK_DAMAGE = reg("attack_damage", 2.0, 3);
    public static final Holder<Attribute> ATTACK_KNOCKBACK = reg("attack_knockback", 0.0, 4);
    public static final Holder<Attribute> ATTACK_SPEED = reg("attack_speed", 4.0, 5);
    public static final Holder<Attribute> FOLLOW_RANGE = reg("follow_range", 32.0, 16);
    public static final Holder<Attribute> GRAVITY = reg("gravity", 0.08, 18);
    public static final Holder<Attribute> JUMP_STRENGTH = reg("jump_strength", 0.42, 19);
    public static final Holder<Attribute> KNOCKBACK_RESISTANCE = reg("knockback_resistance", 0.0, 20);
    public static final Holder<Attribute> LUCK = reg("luck", 0.0, 21);
    public static final Holder<Attribute> MAX_ABSORPTION = reg("max_absorption", 0.0, 22);
    public static final Holder<Attribute> MAX_HEALTH = reg("max_health", 20.0, 23);
    public static final Holder<Attribute> MOVEMENT_SPEED = reg("movement_speed", 0.7, 26);
    public static final Holder<Attribute> SCALE = reg("scale", 1.0, 30);
    public static final Holder<Attribute> STEP_HEIGHT = reg("step_height", 0.6, 33);

    private static Holder<Attribute> reg(String name, double defVal, int id) {
        Attribute attr = new Attribute("attribute.name." + name, defVal, id).setSyncable(true);
        return new Holder.Reference<>(ResourceKey.create(REGISTRY, Identifier.withDefaultNamespace(name)), attr);
    }

    private Attributes() {}
}
