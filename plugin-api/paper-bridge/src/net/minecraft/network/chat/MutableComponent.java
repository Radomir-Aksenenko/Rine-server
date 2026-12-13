package net.minecraft.network.chat;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import net.kyori.adventure.text.serializer.gson.GsonComponentSerializer;
import net.kyori.adventure.text.serializer.plain.PlainTextComponentSerializer;
import net.minecraft.nbt.StringTag;
import net.minecraft.nbt.Tag;
import net.minecraft.network.chat.contents.PlainTextContents;
import net.minecraft.network.chat.contents.TranslatableContents;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/** Vanilla 26.3 `net.minecraft.network.chat.MutableComponent`. */
public class MutableComponent implements Component {
    private final ComponentContents contents;
    private final List<Component> siblings;
    private JsonObject rawJson;
    private Tag rawNbt;

    MutableComponent(ComponentContents contents, List<Component> siblings, JsonObject rawJson) {
        this.contents = contents != null ? contents : ComponentContents.EMPTY;
        this.siblings = siblings != null ? siblings : new ArrayList<>();
        this.rawJson = rawJson;
    }

    MutableComponent withRawNbt(Tag nbt) {
        this.rawNbt = nbt != null ? nbt.copy() : null;
        return this;
    }

    @Override
    public ComponentContents getContents() {
        return contents;
    }

    @Override
    public List<Component> getSiblings() {
        return Collections.unmodifiableList(siblings);
    }

    public MutableComponent append(String text) {
        return append(Component.literal(text));
    }

    public MutableComponent append(Component component) {
        if (component != null) {
            this.rawNbt = null;
            siblings.add(component);
            if (rawJson != null) {
                JsonArray extra = rawJson.has("extra") && rawJson.get("extra").isJsonArray()
                    ? rawJson.getAsJsonArray("extra")
                    : new JsonArray();
                extra.add(JsonParser.parseString(component.toJson()));
                rawJson.add("extra", extra);
            }
        }
        return this;
    }

    @Override
    public String getString() {
        return PlainTextComponentSerializer.plainText().serialize(toAdventure());
    }

    @Override
    public String toJson() {
        if (rawJson != null) {
            return rawJson.toString();
        }
        JsonObject obj = new JsonObject();
        if (contents instanceof PlainTextContents pt) {
            obj.addProperty("text", pt.text());
        } else if (contents instanceof TranslatableContents tc) {
            obj.addProperty("translate", tc.getKey());
            if (tc.getFallback() != null) obj.addProperty("fallback", tc.getFallback());
            if (tc.getArgs().length > 0) {
                JsonArray with = new JsonArray();
                for (Object arg : tc.getArgs()) {
                    if (arg instanceof Component c) {
                        with.add(JsonParser.parseString(c.toJson()));
                    } else {
                        with.add(arg == null ? "" : String.valueOf(arg));
                    }
                }
                obj.add("with", with);
            }
        } else {
            obj.addProperty("text", "");
        }
        if (!siblings.isEmpty()) {
            JsonArray extra = new JsonArray();
            for (Component s : siblings) {
                extra.add(JsonParser.parseString(s.toJson()));
            }
            obj.add("extra", extra);
        }
        return obj.toString();
    }

    @Override
    public Tag toNbt() {
        if (rawNbt != null) {
            return rawNbt.copy();
        }
        if (rawJson == null && siblings.isEmpty() && contents instanceof PlainTextContents pt) {
            return StringTag.valueOf(pt.text());
        }
        if (rawJson != null && rawJson.size() == 1 && rawJson.has("text") && rawJson.get("text").isJsonPrimitive()) {
            return StringTag.valueOf(rawJson.get("text").getAsString());
        }
        return Component.jsonToNbt(JsonParser.parseString(toJson()));
    }

    @Override
    public net.kyori.adventure.text.Component toAdventure() {
        return GsonComponentSerializer.gson().deserialize(toJson());
    }
}
