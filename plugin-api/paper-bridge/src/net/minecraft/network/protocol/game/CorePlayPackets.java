package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;

/**
 * Core typed Vanilla 26.3 (Protocol 777) play packets used by `PacketCodec` and PacketEvents.
 */
public final class CorePlayPackets {
    private CorePlayPackets() {}

    public static final class ClientboundKeepAlivePacket implements Packet<Object> {
        private long id;
        public ClientboundKeepAlivePacket(long id) { this.id = id; }
        public long getId() { return id; }
        public void setId(long id) { this.id = id; }
        @Override public int packetId() { return PacketIds.C_KEEP_ALIVE; }
        public PacketFlow flow() { return PacketFlow.CLIENTBOUND; }
        @Override public void write(FriendlyByteBuf buf) { buf.writeLong(id); }
    }

    public static final class ServerboundKeepAlivePacket implements Packet<Object> {
        private long id;
        public ServerboundKeepAlivePacket(long id) { this.id = id; }
        public long getId() { return id; }
        public void setId(long id) { this.id = id; }
        @Override public int packetId() { return PacketIds.S_KEEP_ALIVE; }
        public PacketFlow flow() { return PacketFlow.SERVERBOUND; }
        @Override public void write(FriendlyByteBuf buf) { buf.writeLong(id); }
    }

    public static final class ClientboundSetEntityMotionPacket implements Packet<Object> {
        private final int entityId;
        private double vx, vy, vz;
        public ClientboundSetEntityMotionPacket(int entityId, double vx, double vy, double vz) {
            this.entityId = entityId; this.vx = vx; this.vy = vy; this.vz = vz;
        }
        public ClientboundSetEntityMotionPacket(int entityId, short xa, short ya, short za) {
            this(entityId, xa / 8000.0, ya / 8000.0, za / 8000.0);
        }
        public int getId() { return entityId; }
        public double getVx() { return vx; }
        public double getVy() { return vy; }
        public double getVz() { return vz; }
        public short getXa() { return (short) Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, Math.round(vx * 8000.0))); }
        public short getYa() { return (short) Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, Math.round(vy * 8000.0))); }
        public short getZa() { return (short) Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, Math.round(vz * 8000.0))); }
        public void setVelocity(short xa, short ya, short za) { this.vx = xa / 8000.0; this.vy = ya / 8000.0; this.vz = za / 8000.0; }
        public void setMovement(double vx, double vy, double vz) { this.vx = vx; this.vy = vy; this.vz = vz; }
        @Override public int packetId() { return PacketIds.C_SET_ENTITY_MOTION; }
        public PacketFlow flow() { return PacketFlow.CLIENTBOUND; }
        @Override public void write(FriendlyByteBuf buf) {
            buf.writeVarInt(entityId);
            buf.writeLpVec3(vx, vy, vz);
        }
    }

    public static final class ClientboundSetHealthPacket implements Packet<Object> {
        private float health;
        private int food;
        private float saturation;
        public ClientboundSetHealthPacket(float health, int food, float saturation) {
            this.health = health; this.food = food; this.saturation = saturation;
        }
        public float getHealth() { return health; }
        public void setHealth(float health) { this.health = health; }
        public int getFood() { return food; }
        public float getSaturation() { return saturation; }
        @Override public int packetId() { return PacketIds.C_SET_HEALTH; }
        public PacketFlow flow() { return PacketFlow.CLIENTBOUND; }
        @Override public void write(FriendlyByteBuf buf) {
            buf.writeFloat(health);
            buf.writeVarInt(food);
            buf.writeFloat(saturation);
        }
    }

    public static final class ClientboundSetTimePacket implements Packet<Object> {
        public record ClockUpdate(int clockId, long totalTicks, float partialTick, float rate) {}
        private final long gameTime;
        private final java.util.List<ClockUpdate> clocks;
        public ClientboundSetTimePacket(long gameTime, java.util.List<ClockUpdate> clocks) {
            this.gameTime = gameTime;
            this.clocks = clocks == null ? java.util.List.of() : java.util.List.copyOf(clocks);
        }
        public ClientboundSetTimePacket(long gameTime, long dayTime, boolean tickDayTime) {
            this(gameTime, java.util.List.of(new ClockUpdate(0, Math.abs(dayTime), 0.0f, tickDayTime ? 1.0f : 0.0f)));
        }
        public long getGameTime() { return gameTime; }
        public long getDayTime() { return clocks.isEmpty() ? 0L : clocks.get(0).totalTicks(); }
        public boolean isTickDayTime() { return !clocks.isEmpty() && clocks.get(0).rate() != 0.0f; }
        public java.util.List<ClockUpdate> getClocks() { return clocks; }
        @Override public int packetId() { return PacketIds.C_SET_TIME; }
        public PacketFlow flow() { return PacketFlow.CLIENTBOUND; }
        @Override public void write(FriendlyByteBuf buf) {
            buf.writeLong(gameTime);
            buf.writeVarInt(clocks.size());
            for (ClockUpdate c : clocks) {
                buf.writeVarInt(c.clockId());
                buf.writeVarLong(c.totalTicks());
                buf.writeFloat(c.partialTick());
                buf.writeFloat(c.rate());
            }
        }
    }

    public static final class ServerboundAcceptTeleportationPacket implements Packet<Object> {
        private int id;
        public ServerboundAcceptTeleportationPacket(int id) { this.id = id; }
        public int getId() { return id; }
        @Override public int packetId() { return PacketIds.S_ACCEPT_TELEPORTATION; }
        public PacketFlow flow() { return PacketFlow.SERVERBOUND; }
        @Override public void write(FriendlyByteBuf buf) { buf.writeVarInt(id); }
    }

    public static final class ServerboundSetCarriedItemPacket implements Packet<Object> {
        private short slot;
        public ServerboundSetCarriedItemPacket(short slot) { this.slot = slot; }
        public int getSlot() { return slot; }
        public void setSlot(short slot) { this.slot = slot; }
        @Override public int packetId() { return PacketIds.S_SET_CARRIED_ITEM; }
        public PacketFlow flow() { return PacketFlow.SERVERBOUND; }
        @Override public void write(FriendlyByteBuf buf) { buf.writeShort(slot); }
    }

    public static final class ServerboundChatCommandPacket implements Packet<Object> {
        private String command;
        public ServerboundChatCommandPacket(String command) { this.command = command == null ? "" : command; }
        public String getCommand() { return command; }
        public void setCommand(String cmd) { this.command = cmd == null ? "" : cmd; }
        @Override public int packetId() { return PacketIds.S_CHAT_COMMAND; }
        public PacketFlow flow() { return PacketFlow.SERVERBOUND; }
        @Override public void write(FriendlyByteBuf buf) { buf.writeUtf(command); }
    }

    public static final class CustomPayloadPacket implements Packet<Object> {
        private final PacketFlow flow;
        private String channel;
        private byte[] payload;
        public CustomPayloadPacket(PacketFlow flow, String channel, byte[] payload) {
            this.flow = flow;
            this.channel = channel == null ? "" : channel;
            this.payload = payload == null ? new byte[0] : payload;
        }
        public String getChannel() { return channel; }
        public byte[] getPayload() { return payload; }
        public void setPayload(byte[] payload) { this.payload = payload == null ? new byte[0] : payload; }
        @Override public int packetId() {
            return flow == PacketFlow.SERVERBOUND ? PacketIds.S_CUSTOM_PAYLOAD : PacketIds.C_CUSTOM_PAYLOAD;
        }
        public PacketFlow flow() { return flow; }
        @Override public void write(FriendlyByteBuf buf) {
            buf.writeUtf(channel);
            buf.writeBytes(payload);
        }
    }
}
