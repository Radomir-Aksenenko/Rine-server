package net.minecraft.nbt;

public final class StringTag implements Tag {
    private final String data;
    private StringTag(String data) { this.data = data == null ? "" : data; }
    public static StringTag valueOf(String data) { return new StringTag(data); }
    @Override public byte getId() { return TAG_STRING; }
    @Override public String getAsString() { return data; }
    @Override public Tag copy() { return this; }
    @Override public String toString() { return "\"" + data.replace("\\", "\\\\").replace("\"", "\\\"") + "\""; }
}
