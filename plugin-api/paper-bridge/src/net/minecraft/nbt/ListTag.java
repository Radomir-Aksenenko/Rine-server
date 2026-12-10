package net.minecraft.nbt;

import java.util.AbstractList;
import java.util.ArrayList;
import java.util.List;

/** Vanilla-compatible `net.minecraft.nbt.ListTag`. */
public class ListTag extends AbstractList<Tag> implements Tag {
    private final List<Tag> list = new ArrayList<>();

    @Override public byte getId() { return TAG_LIST; }
    @Override public String getAsString() { return toString(); }
    @Override public Tag get(int index) { return list.get(index); }
    @Override public int size() { return list.size(); }
    @Override public void add(int index, Tag element) { list.add(index, element); }
    @Override public Tag set(int index, Tag element) { return list.set(index, element); }
    @Override public Tag remove(int index) { return list.remove(index); }

    public CompoundTag getCompound(int index) {
        return index >= 0 && index < list.size() && list.get(index) instanceof CompoundTag c ? c : new CompoundTag();
    }

    public String getString(int index) {
        return index >= 0 && index < list.size() && list.get(index) instanceof StringTag s ? s.getAsString() : "";
    }

    @Override
    public ListTag copy() {
        ListTag out = new ListTag();
        for (Tag t : list) out.add(t.copy());
        return out;
    }

    @Override
    public String toString() {
        StringBuilder sb = new StringBuilder("[");
        for (int i = 0; i < list.size(); i++) {
            if (i > 0) sb.append(',');
            sb.append(list.get(i).toString());
        }
        return sb.append(']').toString();
    }
}
