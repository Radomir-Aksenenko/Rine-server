package net.minecraft.core.particles;

import net.minecraft.network.FriendlyByteBuf;

/** Vanilla 26.3 `net.minecraft.core.particles.SimpleParticleType`. */
public class SimpleParticleType extends ParticleType<SimpleParticleType> implements ParticleOptions {
    public SimpleParticleType(boolean overrideLimiter, int id, String name) {
        super(overrideLimiter, id, name);
    }

    @Override
    public SimpleParticleType getType() {
        return this;
    }

    @Override
    public void writeToNetwork(FriendlyByteBuf buf) {
        buf.writeVarInt(id());
    }
}
