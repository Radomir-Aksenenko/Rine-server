package net.minecraft.nbt;

public final class ByteTag implements Tag {
    private final byte data;
    private ByteTag(byte data) { this.data = data; }
    public static ByteTag valueOf(byte data) { return new ByteTag(data); }
    public static ByteTag valueOf(boolean b) { return new ByteTag((byte) (b ? 1 : 0)); }
    public byte getAsByte() { return data; }
    @Override public byte getId() { return TAG_BYTE; }
    @Override public String getAsString() { return Byte.toString(data); }
    @Override public Tag copy() { return this; }
    @Override public String toString() { return data + "b"; }
}
