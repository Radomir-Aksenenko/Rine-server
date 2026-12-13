package net.minecraft.core.particles;

/** Vanilla 26.3 `net.minecraft.core.particles.ParticleTypes` with exact `minecraft:particle_type` registry IDs. */
public final class ParticleTypes {
    public static final int EFFECT_ID = 23;
    public static final int ENTITY_EFFECT_ID = 28;

    public static final ParticleType<SpellParticleOption> EFFECT = new ParticleType<>(false, EFFECT_ID, "minecraft:effect") {};
    public static final ParticleType<ColorParticleOption> ENTITY_EFFECT = new ParticleType<>(false, ENTITY_EFFECT_ID, "minecraft:entity_effect") {};

    private ParticleTypes() {}
}
