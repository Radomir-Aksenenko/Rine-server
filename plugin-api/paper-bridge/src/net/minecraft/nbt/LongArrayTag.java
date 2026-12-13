package net.minecraft.nbt;

import java.util.Arrays;

public final class LongArrayTag implements Tag {
    private final long[] data;

    public LongArrayTag(long[] data) {
        this.data = data == null ? new long[0] : data;
    }

    public long[] getAsLongArray() { return data; }
    @Override public byte getId() { return TAG_LONG_ARRAY; }
    @Override public String getAsString() { return toString(); }
    @Override public Tag copy() { return new LongArrayTag(Arrays.copyOf(data, data.length)); }

    @Override
    public String toString() {
        StringBuilder sb = new StringBuilder("[L;");
        for (int i = 0; i < data.length; i++) {
            if (i > 0) sb.append(',');
            sb.append(data[i]).append('L');
        }
        return sb.append(']').toString();
    }
}
