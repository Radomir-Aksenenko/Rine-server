package net.minecraft.network.protocol;

import net.minecraft.network.FriendlyByteBuf;

import java.util.Arrays;

/**
 * Lossless raw Protocol 777 packet wrapper for any packet ID not decoded into a
 * specialized `Clientbound*Packet` / `Serverbound*Packet` subclass.
 * Tracks whether payload was mutated so unmodified packets take the zero-copy allow path.
 */
public final class RawPacket implements Packet<Object> {
    private int id;
    private final PacketFlow flow;
    private byte[] payload;
    private boolean modified;

    public RawPacket(int id, PacketFlow flow, byte[] payload) {
        this.id = id;
        this.flow = flow;
        this.payload = payload != null ? payload : new byte[0];
        this.modified = false;
    }

    @Override public int packetId() { return id; }
    public PacketFlow flow() { return flow; }
    public byte[] payload() { return payload; }
    public boolean isModified() { return modified; }

    public void setPacketId(int newId) {
        this.id = newId;
        this.modified = true;
    }

    public void setPayload(byte[] newPayload) {
        this.payload = newPayload != null ? newPayload : new byte[0];
        this.modified = true;
    }

    @Override
    public void write(FriendlyByteBuf buf) {
        buf.writeBytes(payload);
    }

    @Override
    public String toString() {
        return "RawPacket{flow=" + flow + ", id=" + id + ", bytes=" + payload.length + "}";
    }

    public RawPacket copy() {
        return new RawPacket(id, flow, Arrays.copyOf(payload, payload.length));
    }
}
