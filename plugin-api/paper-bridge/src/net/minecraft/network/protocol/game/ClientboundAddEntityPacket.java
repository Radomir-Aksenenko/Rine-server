package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.phys.Vec3;

import java.util.UUID;

/** Protocol 777 `ClientboundAddEntityPacket` (`C_ADD_ENTITY = 1`), used by Citizens, GSit, & hologram plugins. */
public class ClientboundAddEntityPacket implements Packet<Object> {
    private final int id;
    private final UUID uuid;
    private final int typeId;
    private final double x, y, z;
    private final byte xRot, yRot, yHeadRot;
    private final int data;
    private final double vx, vy, vz;

    public ClientboundAddEntityPacket(
        int id, UUID uuid,
        double x, double y, double z,
        float xRot, float yRot,
        EntityType<?> type, int data,
        Vec3 movement, double yHeadRot
    ) {
        this(
            id, uuid,
            type != null ? type.getId() : 0,
            x, y, z,
            xRot, yRot, (float) yHeadRot,
            data,
            movement != null ? movement.x : 0.0,
            movement != null ? movement.y : 0.0,
            movement != null ? movement.z : 0.0
        );
    }

    public ClientboundAddEntityPacket(
        int id, UUID uuid, int typeId,
        double x, double y, double z,
        float xRot, float yRot, float yHeadRot,
        int data
    ) {
        this(id, uuid, typeId, x, y, z, xRot, yRot, yHeadRot, data, 0.0, 0.0, 0.0);
    }

    public ClientboundAddEntityPacket(
        int id, UUID uuid, int typeId,
        double x, double y, double z,
        float xRot, float yRot, float yHeadRot,
        int data,
        double vx, double vy, double vz
    ) {
        this.id = id;
        this.uuid = uuid;
        this.typeId = typeId;
        this.x = x; this.y = y; this.z = z;
        this.xRot = (byte) Math.floor(xRot * 256.0f / 360.0f);
        this.yRot = (byte) Math.floor(yRot * 256.0f / 360.0f);
        this.yHeadRot = (byte) Math.floor(yHeadRot * 256.0f / 360.0f);
        this.data = data;
        this.vx = vx; this.vy = vy; this.vz = vz;
    }

    @Override public int packetId() { return PacketIds.C_ADD_ENTITY; }
    public int getId() { return id; }
    public UUID getUUID() { return uuid; }
    public int getTypeId() { return typeId; }
    public double getX() { return x; }
    public double getY() { return y; }
    public double getZ() { return z; }

    @Override
    public void write(FriendlyByteBuf buf) {
        buf.writeVarInt(id);
        buf.writeUUID(uuid);
        buf.writeVarInt(typeId);
        buf.writeDouble(x);
        buf.writeDouble(y);
        buf.writeDouble(z);
        buf.writeLpVec3(vx, vy, vz);
        buf.writeByte(xRot);
        buf.writeByte(yRot);
        buf.writeByte(yHeadRot);
        buf.writeVarInt(data);
    }
}
