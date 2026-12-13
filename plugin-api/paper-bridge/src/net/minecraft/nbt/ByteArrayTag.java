package net.minecraft.nbt;

import java.util.Arrays;

public final class ByteArrayTag implements Tag {
    private final byte[] data;

    public ByteArrayTag(byte[] data) {
        this.data = data == null ? new byte[0] : data;
    }

    public byte[] getAsByteArray() { return data; }
    @Override public byte getId() { return TAG_BYTE_ARRAY; }
    @Override public String getAsString() { return toString(); }
    @Override public Tag copy() { return new ByteArrayTag(Arrays.copyOf(data, data.length)); }

    @Override
    public String toString() {
        StringBuilder sb = new StringBuilder("[B;");
        for (int i = 0; i < data.length; i++) {
            if (i > 0) sb.append(',');
            sb.append(data[i]).append('B');
        }
        return sb.append(']').toString();
    }
}
