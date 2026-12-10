package net.minecraft.nbt;

public final class FloatTag implements Tag {
    private final float data;
    private FloatTag(float data) { this.data = data; }
    public static FloatTag valueOf(float data) { return new FloatTag(data); }
    public float getAsFloat() { return data; }
    @Override public byte getId() { return TAG_FLOAT; }
    @Override public String getAsString() { return Float.toString(data); }
    @Override public Tag copy() { return this; }
    @Override public String toString() { return data + "f"; }
}
