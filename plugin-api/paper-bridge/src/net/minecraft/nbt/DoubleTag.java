package net.minecraft.nbt;

public final class DoubleTag implements Tag {
    private final double data;
    private DoubleTag(double data) { this.data = data; }
    public static DoubleTag valueOf(double data) { return new DoubleTag(data); }
    public double getAsDouble() { return data; }
    @Override public byte getId() { return TAG_DOUBLE; }
    @Override public String getAsString() { return Double.toString(data); }
    @Override public Tag copy() { return this; }
    @Override public String toString() { return data + "d"; }
}
