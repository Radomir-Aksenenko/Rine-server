package net.minecraft.nbt;

public final class LongTag implements Tag {
    private final long data;
    private LongTag(long data) { this.data = data; }
    public static LongTag valueOf(long data) { return new LongTag(data); }
    public long getAsLong() { return data; }
    @Override public byte getId() { return TAG_LONG; }
    @Override public String getAsString() { return Long.toString(data); }
    @Override public Tag copy() { return this; }
    @Override public String toString() { return data + "L"; }
}
