package net.minecraft.network.chat;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.google.gson.JsonPrimitive;
import net.kyori.adventure.text.serializer.gson.GsonComponentSerializer;
import net.minecraft.nbt.ByteTag;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.DoubleTag;
import net.minecraft.nbt.FloatTag;
import net.minecraft.nbt.IntTag;
import net.minecraft.nbt.ListTag;
import net.minecraft.nbt.LongTag;
import net.minecraft.nbt.ShortTag;
import net.minecraft.nbt.StringTag;
import net.minecraft.nbt.Tag;
import net.minecraft.network.chat.contents.PlainTextContents;
import net.minecraft.network.chat.contents.TranslatableContents;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;

/** Vanilla 26.3 `net.minecraft.network.chat.Component`. */
public interface Component {
    ComponentContents getContents();
    List<Component> getSiblings();
    String getString();
    String toJson();
    Tag toNbt();
    net.kyori.adventure.text.Component toAdventure();

    static MutableComponent empty() {
        return new MutableComponent(ComponentContents.EMPTY, new ArrayList<>(), null);
    }

    static MutableComponent literal(String text) {
        String s = text == null ? "" : text;
        JsonObject obj = new JsonObject();
        obj.addProperty("text", s);
        return new MutableComponent(new PlainTextContents(s), new ArrayList<>(), obj);
    }

    static MutableComponent translatable(String key) {
        return translatable(key, TranslatableContents.NO_ARGS);
    }

    static MutableComponent translatable(String key, Object... args) {
        String k = key == null ? "" : key;
        JsonObject obj = new JsonObject();
        obj.addProperty("translate", k);
        if (args != null && args.length > 0) {
            JsonArray with = new JsonArray();
            for (Object arg : args) {
                if (arg instanceof Component c) {
                    with.add(JsonParser.parseString(c.toJson()));
                } else {
                    with.add(arg == null ? "" : String.valueOf(arg));
                }
            }
            obj.add("with", with);
        }
        return new MutableComponent(new TranslatableContents(k, null, args), new ArrayList<>(), obj);
    }

    static MutableComponent fromJson(String json) {
        if (json == null || json.isEmpty()) {
            return empty();
        }
        try {
            JsonElement el = JsonParser.parseString(json);
            return fromJsonElement(el);
        } catch (Throwable ignored) {
            return literal(json);
        }
    }

    static MutableComponent fromJsonElement(JsonElement el) {
        if (el == null || el.isJsonNull()) {
            return empty();
        }
        if (el.isJsonPrimitive()) {
            return literal(el.getAsString());
        }
        if (el.isJsonArray()) {
            JsonArray arr = el.getAsJsonArray();
            if (arr.isEmpty()) return empty();
            MutableComponent base = fromJsonElement(arr.get(0));
            for (int i = 1; i < arr.size(); i++) {
                base.append(fromJsonElement(arr.get(i)));
            }
            return base;
        }
        if (el.isJsonObject()) {
            JsonObject obj = el.getAsJsonObject();
            ComponentContents contents;
            if (obj.has("translate") && obj.get("translate").isJsonPrimitive()) {
                String key = obj.get("translate").getAsString();
                String fallback = (obj.has("fallback") && obj.get("fallback").isJsonPrimitive())
                    ? obj.get("fallback").getAsString() : null;
                Object[] args = TranslatableContents.NO_ARGS;
                if (obj.has("with") && obj.get("with").isJsonArray()) {
                    JsonArray withArr = obj.getAsJsonArray("with");
                    args = new Object[withArr.size()];
                    for (int i = 0; i < withArr.size(); i++) {
                        args[i] = fromJsonElement(withArr.get(i));
                    }
                }
                contents = new TranslatableContents(key, fallback, args);
            } else if (obj.has("text") && obj.get("text").isJsonPrimitive()) {
                contents = new PlainTextContents(obj.get("text").getAsString());
            } else {
                contents = ComponentContents.EMPTY;
            }
            List<Component> siblings = new ArrayList<>();
            if (obj.has("extra") && obj.get("extra").isJsonArray()) {
                for (JsonElement child : obj.getAsJsonArray("extra")) {
                    siblings.add(fromJsonElement(child));
                }
            }
            return new MutableComponent(contents, siblings, obj.deepCopy());
        }
        return empty();
    }

    static MutableComponent fromAdventure(net.kyori.adventure.text.Component adventure) {
        if (adventure == null) return empty();
        return fromJson(GsonComponentSerializer.gson().serialize(adventure));
    }

    static MutableComponent fromNbt(Tag tag) {
        if (tag == null) return empty();
        if (tag instanceof StringTag s) {
            return literal(s.getAsString()).withRawNbt(tag);
        }
        if (tag instanceof CompoundTag c) {
            return fromJsonElement(nbtToJson(c)).withRawNbt(tag);
        }
        if (tag instanceof ListTag l) {
            if (l.isEmpty()) return empty().withRawNbt(tag);
            MutableComponent base = fromNbt(l.get(0));
            for (int i = 1; i < l.size(); i++) {
                base.append(fromNbt(l.get(i)));
            }
            return base.withRawNbt(tag);
        }
        return literal(tag.getAsString()).withRawNbt(tag);
    }

    private static JsonElement nbtToJson(Tag tag) {
        if (tag instanceof StringTag s) {
            return new JsonPrimitive(s.getAsString());
        }
        if (tag instanceof ByteTag b) {
            // Minecraft network NBT encodes component booleans as ByteTag (0/1)
            return new JsonPrimitive(b.getAsByte() != 0);
        }
        if (tag instanceof ShortTag s) {
            return new JsonPrimitive(s.getAsShort());
        }
        if (tag instanceof IntTag i) {
            return new JsonPrimitive(i.getAsInt());
        }
        if (tag instanceof LongTag l) {
            return new JsonPrimitive(l.getAsLong());
        }
        if (tag instanceof FloatTag f) {
            return new JsonPrimitive(f.getAsFloat());
        }
        if (tag instanceof DoubleTag d) {
            return new JsonPrimitive(d.getAsDouble());
        }
        if (tag instanceof net.minecraft.nbt.IntArrayTag ia) {
            JsonArray arr = new JsonArray();
            for (int v : ia.getAsIntArray()) arr.add(v);
            return arr;
        }
        if (tag instanceof net.minecraft.nbt.ByteArrayTag ba) {
            JsonArray arr = new JsonArray();
            for (byte v : ba.getAsByteArray()) arr.add(v);
            return arr;
        }
        if (tag instanceof net.minecraft.nbt.LongArrayTag la) {
            JsonArray arr = new JsonArray();
            for (long v : la.getAsLongArray()) arr.add(v);
            return arr;
        }
        if (tag instanceof ListTag list) {
            JsonArray arr = new JsonArray();
            for (Tag t : list) {
                if (t instanceof CompoundTag ct && ct.size() == 1 && ct.contains("")) {
                    arr.add(nbtToJson(ct.get("")));
                } else {
                    arr.add(nbtToJson(t));
                }
            }
            return arr;
        }
        if (tag instanceof CompoundTag comp) {
            JsonObject obj = new JsonObject();
            for (String key : comp.getAllKeys()) {
                Tag child = comp.get(key);
                if (child != null) {
                    obj.add(key, nbtToJson(child));
                }
            }
            return obj;
        }
        return new JsonPrimitive(tag.getAsString());
    }

    static Tag jsonToNbt(JsonElement el) {
        if (el == null || el.isJsonNull()) {
            return StringTag.valueOf("");
        }
        if (el.isJsonPrimitive()) {
            JsonPrimitive p = el.getAsJsonPrimitive();
            if (p.isBoolean()) return ByteTag.valueOf((byte) (p.getAsBoolean() ? 1 : 0));
            if (p.isNumber()) {
                double d = p.getAsDouble();
                long l = p.getAsLong();
                if (d == l && l >= Integer.MIN_VALUE && l <= Integer.MAX_VALUE) {
                    return IntTag.valueOf((int) l);
                }
                return DoubleTag.valueOf(d);
            }
            return StringTag.valueOf(p.getAsString());
        }
        if (el.isJsonArray()) {
            ListTag list = new ListTag();
            for (JsonElement child : el.getAsJsonArray()) {
                list.add(jsonToNbt(child));
            }
            return list;
        }
        CompoundTag comp = new CompoundTag();
        for (Map.Entry<String, JsonElement> e : el.getAsJsonObject().entrySet()) {
            comp.put(e.getKey(), jsonToNbt(e.getValue()));
        }
        return comp;
    }
}
