package net.minecraft.nbt;

public final class IntTag implements Tag {
    private final int data;
    private IntTag(int data) { this.data = data; }
    public static IntTag valueOf(int data) { return new IntTag(data); }
    public int getAsInt() { return data; }
    @Override public byte getId() { return TAG_INT; }
    @Override public String getAsString() { return Integer.toString(data); }
    @Override public Tag copy() { return this; }
    @Override public String toString() { return Integer.toString(data); }
}
