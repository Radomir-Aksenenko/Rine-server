package net.minecraft.network;

import io.netty.buffer.ByteBuf;
import io.netty.buffer.ByteBufInputStream;
import io.netty.buffer.ByteBufOutputStream;
import io.netty.buffer.Unpooled;
import net.minecraft.core.BlockPos;
import net.minecraft.nbt.ByteArrayTag;
import net.minecraft.nbt.ByteTag;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.DoubleTag;
import net.minecraft.nbt.FloatTag;
import net.minecraft.nbt.IntArrayTag;
import net.minecraft.nbt.IntTag;
import net.minecraft.nbt.ListTag;
import net.minecraft.nbt.LongArrayTag;
import net.minecraft.nbt.LongTag;
import net.minecraft.nbt.ShortTag;
import net.minecraft.nbt.StringTag;
import net.minecraft.nbt.Tag;
import net.minecraft.network.codec.StreamDecoder;
import net.minecraft.network.codec.StreamEncoder;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.BitSet;
import java.util.EnumSet;
import java.util.UUID;

/**
 * Vanilla-compatible `net.minecraft.network.FriendlyByteBuf` wrapping a real Netty 4.2 `ByteBuf`.
 * Implements exact Minecraft VarInt/VarLong/UTF-8/UUID/BlockPos/Network-NBT wire encoding.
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

    public FriendlyByteBuf writeVarIntArray(int[] array) {
        if (array == null) {
            writeVarInt(0);
            return this;
        }
        writeVarInt(array.length);
        for (int v : array) writeVarInt(v);
        return this;
    }

    public int[] readVarIntArray() {
        return readVarIntArray(readableBytes());
    }

    public int[] readVarIntArray(int maxLength) {
        int len = readVarInt();
        if (len > maxLength) throw new RuntimeException("VarIntArray exceeded maxLength");
        int[] out = new int[len];
        for (int i = 0; i < len; i++) out[i] = readVarInt();
        return out;
    }

    public FriendlyByteBuf writeByteArray(byte[] bytes) {
        writeVarInt(bytes == null ? 0 : bytes.length);
        if (bytes != null) source.writeBytes(bytes);
        return this;
    }

    public byte[] readByteArray() {
        return readByteArray(readableBytes());
    }

    public byte[] readByteArray(int maxSize) {
        int len = readVarInt();
        if (len > maxSize) throw new RuntimeException("ByteArray exceeded maxSize");
        byte[] out = new byte[len];
        source.readBytes(out);
        return out;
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
        return writeUtf(s, 32767);
    }

    public FriendlyByteBuf writeUtf(String s, int maxLength) {
        byte[] bytes = (s == null ? "" : s).getBytes(StandardCharsets.UTF_8);
        writeVarInt(bytes.length);
        source.writeBytes(bytes);
        return this;
    }

    public String readUtf() {
        return readUtf(32767);
    }

    public String readUtf(int maxLength) {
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

    public FriendlyByteBuf writeIdentifier(net.minecraft.resources.Identifier id) {
        writeUtf(id != null ? id.toString() : "minecraft:overworld");
        return this;
    }

    public net.minecraft.resources.Identifier readIdentifier() {
        return net.minecraft.resources.Identifier.parse(readUtf());
    }

    public <E extends Enum<E>> EnumSet<E> readEnumSet(Class<E> enumClass) {
        E[] values = enumClass.getEnumConstants();
        byte[] bytes = new byte[(values.length + 7) / 8];
        source.readBytes(bytes);
        BitSet bitSet = BitSet.valueOf(bytes);
        EnumSet<E> result = EnumSet.noneOf(enumClass);
        for (int i = 0; i < values.length; i++) {
            if (bitSet.get(i)) result.add(values[i]);
        }
        return result;
    }

    public <E extends Enum<E>> void writeEnumSet(EnumSet<E> set, Class<E> enumClass) {
        E[] values = enumClass.getEnumConstants();
        BitSet bitSet = new BitSet(values.length);
        for (int i = 0; i < values.length; i++) {
            if (set.contains(values[i])) bitSet.set(i);
        }
        byte[] raw = bitSet.toByteArray();
        int len = (values.length + 7) / 8;
        byte[] padded = new byte[len];
        System.arraycopy(raw, 0, padded, 0, Math.min(raw.length, len));
        source.writeBytes(padded);
    }

    public static <B extends FriendlyByteBuf, T> T readNullable(B buf, StreamDecoder<? super B, T> decoder) {
        return buf.readBoolean() ? decoder.decode(buf) : null;
    }

    public static <B extends FriendlyByteBuf, T> void writeNullable(B buf, T value, StreamEncoder<? super B, T> encoder) {
        if (value != null) {
            buf.writeBoolean(true);
            encoder.encode(buf, value);
        } else {
            buf.writeBoolean(false);
        }
    }

    public <T> T readNullable(StreamDecoder<? super FriendlyByteBuf, T> decoder) {
        return readBoolean() ? decoder.decode(this) : null;
    }

    public <T> void writeNullable(T value, StreamEncoder<? super FriendlyByteBuf, T> encoder) {
        if (value != null) {
            writeBoolean(true);
            encoder.encode(this, value);
        } else {
            writeBoolean(false);
        }
    }

    /** Writes anonymous network NBT (no root name, protocol >= 764). */
    public FriendlyByteBuf writeNetworkNbt(Tag tag) {
        if (tag == null) {
            source.writeByte(Tag.TAG_END);
            return this;
        }
        try {
            DataOutputStream out = new DataOutputStream(new ByteBufOutputStream(source));
            out.writeByte(tag.getId());
            writeNbtPayload(out, tag);
            out.flush();
        } catch (IOException e) {
            throw new RuntimeException("Failed to write network NBT", e);
        }
        return this;
    }

    /** Reads anonymous network NBT (no root name, protocol >= 764). */
    public Tag readNetworkNbt() {
        try {
            DataInputStream in = new DataInputStream(new ByteBufInputStream(source));
            byte type = in.readByte();
            if (type == Tag.TAG_END) return null;
            return readNbtPayload(in, type, 0);
        } catch (IOException e) {
            throw new RuntimeException("Failed to read network NBT", e);
        }
    }

    private static void writeNbtPayload(DataOutputStream out, Tag tag) throws IOException {
        switch (tag.getId()) {
            case Tag.TAG_END -> {}
            case Tag.TAG_BYTE -> out.writeByte(((ByteTag) tag).getAsByte());
            case Tag.TAG_SHORT -> out.writeShort(((ShortTag) tag).getAsShort());
            case Tag.TAG_INT -> out.writeInt(((IntTag) tag).getAsInt());
            case Tag.TAG_LONG -> out.writeLong(((LongTag) tag).getAsLong());
            case Tag.TAG_FLOAT -> out.writeFloat(((FloatTag) tag).getAsFloat());
            case Tag.TAG_DOUBLE -> out.writeDouble(((DoubleTag) tag).getAsDouble());
            case Tag.TAG_BYTE_ARRAY -> {
                byte[] arr = ((ByteArrayTag) tag).getAsByteArray();
                out.writeInt(arr.length);
                out.write(arr);
            }
            case Tag.TAG_STRING -> out.writeUTF(((StringTag) tag).getAsString());
            case Tag.TAG_LIST -> {
                ListTag list = (ListTag) tag;
                if (list.isEmpty()) {
                    out.writeByte(Tag.TAG_END);
                    out.writeInt(0);
                } else {
                    byte firstId = list.get(0).getId();
                    boolean homogeneousUnwrapped = true;
                    for (Tag elem : list) {
                        if (elem.getId() != firstId) {
                            homogeneousUnwrapped = false;
                            break;
                        }
                        if (firstId == Tag.TAG_COMPOUND && elem instanceof CompoundTag ct && isWrapperCompound(ct)) {
                            homogeneousUnwrapped = false;
                            break;
                        }
                    }
                    if (homogeneousUnwrapped) {
                        out.writeByte(firstId);
                        out.writeInt(list.size());
                        for (Tag elem : list) {
                            writeNbtPayload(out, elem);
                        }
                    } else {
                        out.writeByte(Tag.TAG_COMPOUND);
                        out.writeInt(list.size());
                        for (Tag elem : list) {
                            if (elem instanceof CompoundTag ct && !isWrapperCompound(ct)) {
                                writeNbtPayload(out, ct);
                            } else {
                                CompoundTag wrap = new CompoundTag();
                                wrap.put("", elem);
                                writeNbtPayload(out, wrap);
                            }
                        }
                    }
                }
            }
            case Tag.TAG_COMPOUND -> {
                CompoundTag compound = (CompoundTag) tag;
                for (String key : compound.getAllKeys()) {
                    Tag child = compound.get(key);
                    if (child == null) continue;
                    out.writeByte(child.getId());
                    out.writeUTF(key);
                    writeNbtPayload(out, child);
                }
                out.writeByte(Tag.TAG_END);
            }
            case Tag.TAG_INT_ARRAY -> {
                int[] arr = ((IntArrayTag) tag).getAsIntArray();
                out.writeInt(arr.length);
                for (int v : arr) out.writeInt(v);
            }
            case Tag.TAG_LONG_ARRAY -> {
                long[] arr = ((LongArrayTag) tag).getAsLongArray();
                out.writeInt(arr.length);
                for (long v : arr) out.writeLong(v);
            }
            default -> throw new IOException("Unsupported NBT tag id: " + tag.getId());
        }
    }

    private static Tag readNbtPayload(DataInputStream in, byte type, int depth) throws IOException {
        if (depth > 512) throw new IOException("NBT depth exceeded");
        return switch (type) {
            case Tag.TAG_BYTE -> ByteTag.valueOf(in.readByte());
            case Tag.TAG_SHORT -> ShortTag.valueOf(in.readShort());
            case Tag.TAG_INT -> IntTag.valueOf(in.readInt());
            case Tag.TAG_LONG -> LongTag.valueOf(in.readLong());
            case Tag.TAG_FLOAT -> FloatTag.valueOf(in.readFloat());
            case Tag.TAG_DOUBLE -> DoubleTag.valueOf(in.readDouble());
            case Tag.TAG_BYTE_ARRAY -> {
                int len = in.readInt();
                byte[] arr = new byte[len];
                in.readFully(arr);
                yield new ByteArrayTag(arr);
            }
            case Tag.TAG_STRING -> StringTag.valueOf(in.readUTF());
            case Tag.TAG_LIST -> {
                byte elemType = in.readByte();
                int len = in.readInt();
                ListTag list = new ListTag();
                for (int i = 0; i < len; i++) {
                    Tag elem = readNbtPayload(in, elemType, depth + 1);
                    if (elemType == Tag.TAG_COMPOUND && elem instanceof CompoundTag ct && isWrapperCompound(ct)) {
                        Tag unwrapped = ct.get("");
                        if (unwrapped != null) {
                            elem = unwrapped;
                        }
                    }
                    list.add(elem);
                }
                yield list;
            }
            case Tag.TAG_COMPOUND -> {
                CompoundTag map = new CompoundTag();
                byte childType;
                while ((childType = in.readByte()) != Tag.TAG_END) {
                    String key = in.readUTF();
                    map.put(key, readNbtPayload(in, childType, depth + 1));
                }
                yield map;
            }
            case Tag.TAG_INT_ARRAY -> {
                int len = in.readInt();
                int[] arr = new int[len];
                for (int i = 0; i < len; i++) arr[i] = in.readInt();
                yield new IntArrayTag(arr);
            }
            case Tag.TAG_LONG_ARRAY -> {
                int len = in.readInt();
                long[] arr = new long[len];
                for (int i = 0; i < len; i++) arr[i] = in.readLong();
                yield new LongArrayTag(arr);
            }
            default -> throw new IOException("Unknown NBT tag id: " + type);
        };
    }

    private static boolean isWrapperCompound(CompoundTag ct) {
        return ct.size() == 1 && ct.contains("");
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
