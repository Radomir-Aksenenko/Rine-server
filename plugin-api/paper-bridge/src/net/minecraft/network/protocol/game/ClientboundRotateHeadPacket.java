package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.world.entity.Entity;

/** Protocol 777 `ClientboundRotateHeadPacket` (`C_ROTATE_HEAD = 85`). */
public class ClientboundRotateHeadPacket implements Packet<Object> {
    private final int entityId;
    private final byte yHeadRot;

    public ClientboundRotateHeadPacket(Entity entity, byte yHeadRot) {
        this.entityId = entity.getId();
        this.yHeadRot = yHeadRot;
    }

    public ClientboundRotateHeadPacket(int entityId, byte yHeadRot) {
        this.entityId = entityId;
        this.yHeadRot = yHeadRot;
    }

    @Override public int packetId() { return PacketIds.C_ROTATE_HEAD; }
    public int getEntityId() { return entityId; }
    public byte getYHeadRot() { return yHeadRot; }

    @Override
    public void write(FriendlyByteBuf buf) {
        buf.writeVarInt(entityId);
        buf.writeByte(yHeadRot);
    }
}
