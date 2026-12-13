package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.world.entity.LivingEntity;

/** Protocol 777 `ClientboundHurtAnimationPacket` (`C_HURT_ANIMATION = 43`). */
public record ClientboundHurtAnimationPacket(int id, float yaw) implements Packet<Object> {
    public ClientboundHurtAnimationPacket(LivingEntity entity) {
        this(entity.getId(), entity.getHurtDir());
    }

    @Override
    public int packetId() {
        return PacketIds.C_HURT_ANIMATION;
    }

    @Override
    public void write(FriendlyByteBuf buf) {
        buf.writeVarInt(id);
        buf.writeFloat(yaw);
    }
}
