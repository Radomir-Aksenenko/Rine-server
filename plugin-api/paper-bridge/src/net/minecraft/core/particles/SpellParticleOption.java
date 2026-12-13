package net.minecraft.core.particles;

import net.minecraft.network.FriendlyByteBuf;

/** Vanilla 26.3 `net.minecraft.core.particles.SpellParticleOption`. */
public class SpellParticleOption implements ParticleOptions {
    private final ParticleType<SpellParticleOption> type;
    public final int color;
    private final float power;

    private SpellParticleOption(ParticleType<SpellParticleOption> type, int color, float power) {
        this.type = type;
        this.color = color;
        this.power = power;
    }

    @Override
    public ParticleType<SpellParticleOption> getType() {
        return type;
    }

    public float getRed() {
        return ((color >>> 16) & 0xFF) / 255.0f;
    }

    public float getGreen() {
        return ((color >>> 8) & 0xFF) / 255.0f;
    }

    public float getBlue() {
        return (color & 0xFF) / 255.0f;
    }

    public float getPower() {
        return power;
    }

    @Override
    public void writeToNetwork(FriendlyByteBuf buf) {
        buf.writeVarInt(type.id());
        buf.writeInt(color);
        buf.writeFloat(power);
    }

    public static SpellParticleOption create(ParticleType<SpellParticleOption> type, int color, float power) {
        return new SpellParticleOption(type, color, power);
    }

    public static SpellParticleOption create(
        ParticleType<SpellParticleOption> type,
        float red,
        float green,
        float blue,
        float power
    ) {
        int r = Math.max(0, Math.min(255, Math.round(red * 255.0f)));
        int g = Math.max(0, Math.min(255, Math.round(green * 255.0f)));
        int b = Math.max(0, Math.min(255, Math.round(blue * 255.0f)));
        return new SpellParticleOption(type, (0xFF << 24) | (r << 16) | (g << 8) | b, power);
    }
}
