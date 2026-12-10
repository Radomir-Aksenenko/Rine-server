package net.minecraft.nbt;

public final class ShortTag implements Tag {
    private final short data;
    private ShortTag(short data) { this.data = data; }
    public static ShortTag valueOf(short data) { return new ShortTag(data); }
    public short getAsShort() { return data; }
    @Override public byte getId() { return TAG_SHORT; }
    @Override public String getAsString() { return Short.toString(data); }
    @Override public Tag copy() { return this; }
    @Override public String toString() { return data + "s"; }
}
