package net.minecraft.nbt;

import java.util.Arrays;

public final class IntArrayTag implements Tag {
    private final int[] data;

    public IntArrayTag(int[] data) {
        this.data = data == null ? new int[0] : data;
    }

    public int[] getAsIntArray() { return data; }
    @Override public byte getId() { return TAG_INT_ARRAY; }
    @Override public String getAsString() { return toString(); }
    @Override public Tag copy() { return new IntArrayTag(Arrays.copyOf(data, data.length)); }

    @Override
    public String toString() {
        StringBuilder sb = new StringBuilder("[I;");
        for (int i = 0; i < data.length; i++) {
            if (i > 0) sb.append(',');
            sb.append(data[i]);
        }
        return sb.append(']').toString();
    }
}
