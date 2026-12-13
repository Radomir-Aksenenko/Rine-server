package rine.paper;

import com.google.gson.Gson;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.serializer.gson.GsonComponentSerializer;
import net.kyori.adventure.text.serializer.plain.PlainTextComponentSerializer;

import java.util.LinkedHashMap;
import java.util.Map;

/** Fast Gson + Adventure JSON helpers for Rine's Rust <-> JVM wire protocol. */
public final class RineJson {
    public static final Gson GSON = new Gson();

    private RineJson() {}

    public static String action(String actionName, Object... kv) {
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("action", actionName);
        for (int i = 0; i + 1 < kv.length; i += 2) {
            m.put(String.valueOf(kv[i]), kv[i + 1]);
        }
        return GSON.toJson(m);
    }

    public static String obj(Object... kv) {
        Map<String, Object> m = new LinkedHashMap<>();
        for (int i = 0; i + 1 < kv.length; i += 2) {
            m.put(String.valueOf(kv[i]), kv[i + 1]);
        }
        return GSON.toJson(m);
    }

    public static String query(String queryName, Object... kv) {
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("query", queryName);
        for (int i = 0; i + 1 < kv.length; i += 2) {
            m.put(String.valueOf(kv[i]), kv[i + 1]);
        }
        return GSON.toJson(m);
    }

    public static JsonObject parseObject(String json) {
        if (json == null || json.isEmpty()) return new JsonObject();
        try {
            return JsonParser.parseString(json).getAsJsonObject();
        } catch (Throwable t) {
            return new JsonObject();
        }
    }

    public static String componentToJson(Component c) {
        if (c == null) return "{\"text\":\"\"}";
        return GsonComponentSerializer.gson().serialize(c);
    }

    public static String componentToPlain(Component c) {
        if (c == null) return "";
        return PlainTextComponentSerializer.plainText().serialize(c);
    }
}
