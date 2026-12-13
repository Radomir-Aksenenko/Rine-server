package net.minecraft.core.particles;

import net.minecraft.network.FriendlyByteBuf;

/** Vanilla 26.3 `net.minecraft.core.particles.ParticleOptions`. */
public interface ParticleOptions {
    ParticleType<?> getType();
    void writeToNetwork(FriendlyByteBuf buf);
}
