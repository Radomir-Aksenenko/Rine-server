package net.minecraft.core.particles;

import net.minecraft.network.FriendlyByteBuf;

/** Vanilla 26.3 `net.minecraft.core.particles.ColorParticleOption`. */
public class ColorParticleOption implements ParticleOptions {
    private final ParticleType<ColorParticleOption> type;
    private final int color;

    private ColorParticleOption(ParticleType<ColorParticleOption> type, int color) {
        this.type = type;
        this.color = color;
    }

    @Override
    public ParticleType<ColorParticleOption> getType() {
        return type;
    }

    public int getColor() {
        return color;
    }

    @Override
    public void writeToNetwork(FriendlyByteBuf buf) {
        buf.writeVarInt(type.id());
        buf.writeInt(color);
    }

    public static ColorParticleOption create(ParticleType<ColorParticleOption> type, int color) {
        return new ColorParticleOption(type, color);
    }

    public static ColorParticleOption create(ParticleType<ColorParticleOption> type, float red, float green, float blue) {
        int r = Math.max(0, Math.min(255, Math.round(red * 255.0f)));
        int g = Math.max(0, Math.min(255, Math.round(green * 255.0f)));
        int b = Math.max(0, Math.min(255, Math.round(blue * 255.0f)));
        return new ColorParticleOption(type, (0xFF << 24) | (r << 16) | (g << 8) | b);
    }
}
