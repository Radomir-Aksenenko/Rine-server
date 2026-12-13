package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.level.Level;

/** Protocol 777 `ClientboundMoveEntityPacket`. */
public abstract class ClientboundMoveEntityPacket implements Packet<Object> {
    private static final int ON_GROUND_FLAG = 1;

    protected final int entityId;
    protected final VecDelta delta;
    protected final byte yRot;
    protected final byte xRot;
    protected final boolean onGround;
    protected final boolean hasRot;
    protected final boolean hasPos;

    protected static int packProperties(boolean onGround, int stepCount) {
        return (onGround ? ON_GROUND_FLAG : 0) | (stepCount << 1);
    }

    protected ClientboundMoveEntityPacket(
        int entityId, VecDelta delta, byte yRot, byte xRot, boolean onGround, boolean hasRot, boolean hasPos
    ) {
        this.entityId = entityId;
        this.delta = delta;
        this.yRot = yRot;
        this.xRot = xRot;
        this.onGround = onGround;
        this.hasRot = hasRot;
        this.hasPos = hasPos;
    }

    public Entity getEntity(Level level) {
        return level != null ? level.getEntity(entityId) : null;
    }

    public VecDelta getPositionDelta() { return delta; }
    public float getYRot() { return yRot * 360.0f / 256.0f; }
    public float getXRot() { return xRot * 360.0f / 256.0f; }
    public boolean hasRotation() { return hasRot; }
    public boolean hasPosition() { return hasPos; }
    public boolean isOnGround() { return onGround; }

    public static class Pos extends ClientboundMoveEntityPacket {
        public Pos(int id, VecDelta delta, boolean onGround) {
            super(id, delta, (byte) 0, (byte) 0, onGround, false, true);
        }

        @Override
        public int packetId() {
            return PacketIds.C_MOVE_ENTITY_POS;
        }

        @Override
        public void write(FriendlyByteBuf output) {
            output.writeVarInt(entityId);
            output.writeVarInt(packProperties(onGround, delta.stepCount()));
            VecDelta.write(output, delta);
        }
    }

    public static class PosRot extends ClientboundMoveEntityPacket {
        public PosRot(int id, VecDelta delta, byte yRot, byte xRot, boolean onGround) {
            super(id, delta, yRot, xRot, onGround, true, true);
        }

        @Override
        public int packetId() {
            return PacketIds.C_MOVE_ENTITY_POS_ROT;
        }

        @Override
        public void write(FriendlyByteBuf output) {
            output.writeVarInt(entityId);
            output.writeVarInt(packProperties(onGround, delta.stepCount()));
            VecDelta.write(output, delta);
            output.writeByte(yRot);
            output.writeByte(xRot);
        }
    }

    public static class Rot extends ClientboundMoveEntityPacket {
        public Rot(int id, byte yRot, byte xRot, boolean onGround) {
            super(id, VecDelta.ZERO, yRot, xRot, onGround, true, false);
        }

        @Override
        public int packetId() {
            return PacketIds.C_MOVE_ENTITY_ROT;
        }

        @Override
        public void write(FriendlyByteBuf output) {
            output.writeVarInt(entityId);
            output.writeBoolean(onGround);
            output.writeByte(yRot);
            output.writeByte(xRot);
        }
    }
}
