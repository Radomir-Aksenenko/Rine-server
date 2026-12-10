package net.minecraft.network;

import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import net.minecraft.core.BlockPos;

import java.nio.charset.StandardCharsets;
import java.util.UUID;

/**
 * Vanilla-compatible `net.minecraft.network.FriendlyByteBuf` wrapping a real Netty 4.2 `ByteBuf`.
 * Implements exact Minecraft VarInt/VarLong/UTF-8/UUID/BlockPos wire encoding.
 */
public class FriendlyByteBuf {
    private final ByteBuf source;

    public FriendlyByteBuf(ByteBuf source) {
        this.source = source != null ? source : Unpooled.buffer();
    }

    public ByteBuf unwrap() { return source; }
    public int readableBytes() { return source.readableBytes(); }
    public int writerIndex() { return source.writerIndex(); }
    public int readerIndex() { return source.readerIndex(); }
    public FriendlyByteBuf writeByte(int v) { source.writeByte(v); return this; }
    public FriendlyByteBuf writeBoolean(boolean v) { source.writeBoolean(v); return this; }
    public FriendlyByteBuf writeShort(int v) { source.writeShort(v); return this; }
    public FriendlyByteBuf writeInt(int v) { source.writeInt(v); return this; }
    public FriendlyByteBuf writeLong(long v) { source.writeLong(v); return this; }
    public FriendlyByteBuf writeFloat(float v) { source.writeFloat(v); return this; }
    public FriendlyByteBuf writeDouble(double v) { source.writeDouble(v); return this; }
    public FriendlyByteBuf writeBytes(byte[] src) { source.writeBytes(src); return this; }
    public FriendlyByteBuf writeBytes(ByteBuf src) { source.writeBytes(src); return this; }

    public byte readByte() { return source.readByte(); }
    public short readUnsignedByte() { return source.readUnsignedByte(); }
    public boolean readBoolean() { return source.readBoolean(); }
    public short readShort() { return source.readShort(); }
    public int readInt() { return source.readInt(); }
    public long readLong() { return source.readLong(); }
    public float readFloat() { return source.readFloat(); }
    public double readDouble() { return source.readDouble(); }

    public FriendlyByteBuf writeVarInt(int value) {
        int v = value;
        while ((v & ~0x7F) != 0) {
            source.writeByte((v & 0x7F) | 0x80);
            v >>>= 7;
        }
        source.writeByte(v);
        return this;
    }

    public int readVarInt() {
        int numRead = 0;
        int result = 0;
        byte read;
        do {
            read = source.readByte();
            int value = (read & 0x7F);
            result |= (value << (7 * numRead));
            numRead++;
            if (numRead > 5) throw new RuntimeException("VarInt is too big");
        } while ((read & 0x80) != 0);
        return result;
    }

    public FriendlyByteBuf writeVarLong(long value) {
        long v = value;
        while ((v & ~0x7FL) != 0L) {
            source.writeByte(((int) (v & 0x7FL)) | 0x80);
            v >>>= 7;
        }
        source.writeByte((int) v);
        return this;
    }

    public long readVarLong() {
        int numRead = 0;
        long result = 0L;
        byte read;
        do {
            read = source.readByte();
            long value = (read & 0x7F);
            result |= (value << (7 * numRead));
            numRead++;
            if (numRead > 10) throw new RuntimeException("VarLong is too big");
        } while ((read & 0x80) != 0);
        return result;
    }

    public FriendlyByteBuf writeUtf(String s) {
        byte[] bytes = (s == null ? "" : s).getBytes(StandardCharsets.UTF_8);
        writeVarInt(bytes.length);
        source.writeBytes(bytes);
        return this;
    }

    public String readUtf() {
        int len = readVarInt();
        byte[] bytes = new byte[len];
        source.readBytes(bytes);
        return new String(bytes, StandardCharsets.UTF_8);
    }

    public FriendlyByteBuf writeUUID(UUID uuid) {
        source.writeLong(uuid.getMostSignificantBits());
        source.writeLong(uuid.getLeastSignificantBits());
        return this;
    }

    public UUID readUUID() {
        return new UUID(source.readLong(), source.readLong());
    }

    public FriendlyByteBuf writeBlockPos(BlockPos pos) {
        source.writeLong(pos.asLong());
        return this;
    }

    public BlockPos readBlockPos() {
        return BlockPos.of(source.readLong());
    }

    public byte[] toByteArray() {
        byte[] out = new byte[source.readableBytes()];
        source.getBytes(source.readerIndex(), out);
        return out;
    }
}
