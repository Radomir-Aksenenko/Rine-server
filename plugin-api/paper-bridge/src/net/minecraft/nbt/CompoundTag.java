package net.minecraft.nbt;

import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.Set;

/** Vanilla-compatible `net.minecraft.nbt.CompoundTag` with insertion-order preservation. */
public class CompoundTag implements Tag {
    private final Map<String, Tag> tags = new LinkedHashMap<>();

    @Override public byte getId() { return TAG_COMPOUND; }
    @Override public String getAsString() { return toString(); }

    public int size() { return tags.size(); }
    public boolean isEmpty() { return tags.isEmpty(); }
    public Set<String> getAllKeys() { return Collections.unmodifiableSet(tags.keySet()); }
    public boolean contains(String key) { return tags.containsKey(key); }
    public boolean contains(String key, int type) {
        Tag t = tags.get(key);
        return t != null && (type == 99 ? isNumeric(t.getId()) : t.getId() == type);
    }

    private static boolean isNumeric(byte id) {
        return id >= TAG_BYTE && id <= TAG_DOUBLE;
    }

    public Tag put(String key, Tag value) { return tags.put(key, value); }
    public Tag get(String key) { return tags.get(key); }
    public void remove(String key) { tags.remove(key); }

    public void putByte(String key, byte v) { tags.put(key, ByteTag.valueOf(v)); }
    public void putBoolean(String key, boolean v) { putByte(key, (byte) (v ? 1 : 0)); }
    public void putShort(String key, short v) { tags.put(key, ShortTag.valueOf(v)); }
    public void putInt(String key, int v) { tags.put(key, IntTag.valueOf(v)); }
    public void putLong(String key, long v) { tags.put(key, LongTag.valueOf(v)); }
    public void putFloat(String key, float v) { tags.put(key, FloatTag.valueOf(v)); }
    public void putDouble(String key, double v) { tags.put(key, DoubleTag.valueOf(v)); }
    public void putString(String key, String v) { tags.put(key, StringTag.valueOf(v)); }

    public byte getByte(String key) { return tags.get(key) instanceof ByteTag t ? t.getAsByte() : 0; }
    public boolean getBoolean(String key) { return getByte(key) != 0; }
    public short getShort(String key) { return tags.get(key) instanceof ShortTag t ? t.getAsShort() : 0; }
    public int getInt(String key) { return tags.get(key) instanceof IntTag t ? t.getAsInt() : 0; }
    public long getLong(String key) { return tags.get(key) instanceof LongTag t ? t.getAsLong() : 0L; }
    public float getFloat(String key) { return tags.get(key) instanceof FloatTag t ? t.getAsFloat() : 0.0f; }
    public double getDouble(String key) { return tags.get(key) instanceof DoubleTag t ? t.getAsDouble() : 0.0d; }
    public String getString(String key) { return tags.get(key) instanceof StringTag t ? t.getAsString() : ""; }
    public CompoundTag getCompound(String key) { return tags.get(key) instanceof CompoundTag c ? c : new CompoundTag(); }
    public ListTag getList(String key, int elemType) { return tags.get(key) instanceof ListTag l ? l : new ListTag(); }

    @Override
    public CompoundTag copy() {
        CompoundTag out = new CompoundTag();
        for (Map.Entry<String, Tag> e : tags.entrySet()) {
            out.tags.put(e.getKey(), e.getValue().copy());
        }
        return out;
    }

    @Override
    public String toString() {
        StringBuilder sb = new StringBuilder("{");
        boolean first = true;
        for (Map.Entry<String, Tag> e : tags.entrySet()) {
            if (!first) sb.append(',');
            first = false;
            sb.append(e.getKey()).append(':').append(e.getValue().toString());
        }
        return sb.append('}').toString();
    }
}
