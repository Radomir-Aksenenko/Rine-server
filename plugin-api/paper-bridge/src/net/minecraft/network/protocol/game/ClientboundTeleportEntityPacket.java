package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.world.entity.PositionMoveRotation;
import net.minecraft.world.entity.Relative;

import java.util.Set;

/** Protocol 777 `ClientboundTeleportEntityPacket` (`C_TELEPORT_ENTITY = 128`). */
public record ClientboundTeleportEntityPacket(
    int id,
    PositionMoveRotation change,
    Set<Relative> relatives,
    boolean onGround
) implements Packet<Object> {
    public static ClientboundTeleportEntityPacket teleport(
        int id, PositionMoveRotation values, Set<Relative> relatives, boolean onGround
    ) {
        return new ClientboundTeleportEntityPacket(id, values, relatives, onGround);
    }

    @Override
    public int packetId() {
        return PacketIds.C_TELEPORT_ENTITY;
    }

    @Override
    public void write(FriendlyByteBuf buf) {
        buf.writeVarInt(id);
        buf.writeDouble(change.position().x());
        buf.writeDouble(change.position().y());
        buf.writeDouble(change.position().z());
        buf.writeDouble(change.deltaMovement().x());
        buf.writeDouble(change.deltaMovement().y());
        buf.writeDouble(change.deltaMovement().z());
        buf.writeFloat(change.yRot());
        buf.writeFloat(change.xRot());
        buf.writeInt(Relative.pack(relatives));
        buf.writeBoolean(onGround);
    }
}
