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

    public double[] readLpVec3() {
        int lowest = source.readUnsignedByte();
        if (lowest == 0) {
            return new double[] { 0.0, 0.0, 0.0 };
        }
        int middle = source.readUnsignedByte();
        long highest = source.readUnsignedInt();
        long buffer = (highest << 16) | ((long) middle << 8) | (long) lowest;
        long scale = lowest & 3L;
        if ((lowest & 4) == 4) {
            scale |= ((long) readVarInt() & 0xFFFFFFFFL) << 2;
        }
        return new double[] {
            lpUnpack(buffer >> 3) * scale,
            lpUnpack(buffer >> 18) * scale,
            lpUnpack(buffer >> 33) * scale
        };
    }

    public FriendlyByteBuf writeLpVec3(double x, double y, double z) {
        double sx = lpSanitize(x);
        double sy = lpSanitize(y);
        double sz = lpSanitize(z);
        double max = Math.max(Math.abs(sx), Math.max(Math.abs(sy), Math.abs(sz)));
        if (max < 3.051944088384301E-5) {
            source.writeByte(0);
            return this;
        }
        long scale = (long) Math.ceil(max);
        if ((double) scale < max) scale++;
        boolean partial = (scale & 3L) != scale;
        long markers = partial ? ((scale & 3L) | 4L) : scale;
        long xn = lpPack(sx / (double) scale) << 3;
        long yn = lpPack(sy / (double) scale) << 18;
        long zn = lpPack(sz / (double) scale) << 33;
        long buffer = markers | xn | yn | zn;
        source.writeByte((byte) buffer);
        source.writeByte((byte) (buffer >> 8));
        source.writeInt((int) (buffer >> 16));
        if (partial) {
            writeVarInt((int) (scale >> 2));
        }
        return this;
    }

    private static double lpSanitize(double v) {
        if (Double.isNaN(v)) return 0.0;
        return Math.max(-1.7179869183E10, Math.min(1.7179869183E10, v));
    }

    private static long lpPack(double v) {
        return Math.round((v * 0.5 + 0.5) * 32766.0);
    }

    private static double lpUnpack(long v) {
        return Math.min(v & 32767L, 32766.0) * 2.0 / 32766.0 - 1.0;
    }

    public byte[] toByteArray() {
        byte[] out = new byte[source.readableBytes()];
        source.getBytes(source.readerIndex(), out);
        return out;
    }
}
