package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;

/** Protocol 777 `ServerboundMovePlayerPacket` (`S_MOVE_PLAYER_* = 30..33`), inspected by GrimAC. */
public class ServerboundMovePlayerPacket implements Packet<Object> {
    protected final int packetId;
    protected double x, y, z;
    protected float yRot, xRot;
    protected boolean hasPos, hasRot;
    protected byte flags;

    public ServerboundMovePlayerPacket(int packetId, double x, double y, double z, float yRot, float xRot, boolean hasPos, boolean hasRot, byte flags) {
        this.packetId = packetId;
        this.x = x; this.y = y; this.z = z;
        this.yRot = yRot; this.xRot = xRot;
        this.hasPos = hasPos; this.hasRot = hasRot;
        this.flags = flags;
    }

    @Override public int packetId() { return packetId; }
    public double getX(double fallback) { return hasPos ? x : fallback; }
    public double getY(double fallback) { return hasPos ? y : fallback; }
    public double getZ(double fallback) { return hasPos ? z : fallback; }
    public float getYRot(float fallback) { return hasRot ? yRot : fallback; }
    public float getXRot(float fallback) { return hasRot ? xRot : fallback; }
    public boolean isOnGround() { return (flags & 1) != 0; }
    public boolean horizontalCollision() { return (flags & 2) != 0; }
    public boolean hasPosition() { return hasPos; }
    public boolean hasRotation() { return hasRot; }

    public void setPos(double x, double y, double z) { this.x = x; this.y = y; this.z = z; }
    public void setRot(float yRot, float xRot) { this.yRot = yRot; this.xRot = xRot; }

    @Override
    public void write(FriendlyByteBuf buf) {
        if (hasPos) { buf.writeDouble(x); buf.writeDouble(y); buf.writeDouble(z); }
        if (hasRot) { buf.writeFloat(yRot); buf.writeFloat(xRot); }
        buf.writeByte(flags);
    }

    public static ServerboundMovePlayerPacket decode(int id, FriendlyByteBuf buf) {
        return switch (id) {
            case PacketIds.S_MOVE_PLAYER_POS ->
                new ServerboundMovePlayerPacket(id, buf.readDouble(), buf.readDouble(), buf.readDouble(), 0f, 0f, true, false, buf.readByte());
            case PacketIds.S_MOVE_PLAYER_POS_ROT ->
                new ServerboundMovePlayerPacket(id, buf.readDouble(), buf.readDouble(), buf.readDouble(), buf.readFloat(), buf.readFloat(), true, true, buf.readByte());
            case PacketIds.S_MOVE_PLAYER_ROT ->
                new ServerboundMovePlayerPacket(id, 0, 0, 0, buf.readFloat(), buf.readFloat(), false, true, buf.readByte());
            default ->
                new ServerboundMovePlayerPacket(id, 0, 0, 0, 0f, 0f, false, false, buf.readByte());
        };
    }
}
