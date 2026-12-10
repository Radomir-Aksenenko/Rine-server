package net.minecraft.network.protocol;

import net.minecraft.network.FriendlyByteBuf;

/** Base interface for all NMS `net.minecraft.network.protocol.Packet` types. */
public interface Packet<T> {
    /** Exact Protocol 777 (26.3) packet ID. */
    int packetId();

    /** Encodes the packet payload (excluding the leading packet ID VarInt). */
    void write(FriendlyByteBuf buf);

    /** Encodes full wire bytes: `[varint packetId][payload]`. */
    default byte[] encodeFull() {
        FriendlyByteBuf buf = new FriendlyByteBuf(io.netty.buffer.Unpooled.buffer());
        buf.writeVarInt(packetId());
        write(buf);
        byte[] out = buf.toByteArray();
        buf.unwrap().release();
        return out;
    }
}
