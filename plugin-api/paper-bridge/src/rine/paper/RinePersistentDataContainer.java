package rine.paper;

import org.bukkit.NamespacedKey;
import org.bukkit.persistence.PersistentDataAdapterContext;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.persistence.PersistentDataType;

import java.util.Collections;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * In-memory Paper/Bukkit `PersistentDataContainer` supporting all primitive and custom
 * `PersistentDataType` adapters, nested containers, and `copyTo`.
 */
public final class RinePersistentDataContainer {
    private final Map<NamespacedKey, Object> raw = new ConcurrentHashMap<>();
    private final PersistentDataAdapterContext adapterContext;
    private final PersistentDataContainer bukkit;
    private volatile String scope;

    public RinePersistentDataContainer() {
        this.adapterContext = () -> new RinePersistentDataContainer().asBukkit();
        this.bukkit = Proxies.implement(PersistentDataContainer.class, this);
    }

    public void bindScope(String scope) {
        this.scope = scope;
        if (scope == null || !NativeBridge.isNativeReady()) return;
        try {
            com.google.gson.JsonObject res = RineJson.parseObject(
                NativeBridge.querySync(RineJson.query("get_pdc", "scope", scope))
            );
            if (res.has("entries") && res.get("entries").isJsonArray()) {
                for (com.google.gson.JsonElement el : res.getAsJsonArray("entries")) {
                    if (!el.isJsonArray() || el.getAsJsonArray().size() < 2) continue;
                    String k = el.getAsJsonArray().get(0).getAsString();
                    String v = el.getAsJsonArray().get(1).getAsString();
                    NamespacedKey nk = NamespacedKey.fromString(k);
                    if (nk != null) raw.putIfAbsent(nk, decodePrimitive(v));
                }
            }
        } catch (Throwable ignored) {}
    }

    private static String encodePrimitive(Object p) {
        if (p instanceof String s) return "s:" + s;
        if (p instanceof Integer i) return "i:" + i;
        if (p instanceof Long l) return "l:" + l;
        if (p instanceof Double d) return "d:" + d;
        if (p instanceof Float f) return "f:" + f;
        if (p instanceof Byte b) return "b:" + b;
        if (p instanceof Short s) return "h:" + s;
        return "s:" + p;
    }

    private static Object decodePrimitive(String enc) {
        if (enc == null || enc.length() < 2 || enc.charAt(1) != ':') return enc;
        String v = enc.substring(2);
        try {
            return switch (enc.charAt(0)) {
                case 'i' -> Integer.parseInt(v);
                case 'l' -> Long.parseLong(v);
                case 'd' -> Double.parseDouble(v);
                case 'f' -> Float.parseFloat(v);
                case 'b' -> Byte.parseByte(v);
                case 'h' -> Short.parseShort(v);
                default -> v;
            };
        } catch (NumberFormatException e) {
            return v;
        }
    }

    public PersistentDataContainer asBukkit() {
        return bukkit;
    }

    public Map<NamespacedKey, Object> rawEntries() {
        return Collections.unmodifiableMap(raw);
    }

    public <P, C> void set(NamespacedKey key, PersistentDataType<P, C> type, C value) {
        if (key == null || type == null || value == null) return;
        P prim = type.toPrimitive(value, adapterContext);
        raw.put(key, prim);
        String sc = this.scope;
        if (sc != null) {
            NativeBridge.pushAction(RineJson.action("set_pdc_entry",
                "scope", sc, "key", key.toString(), "value", encodePrimitive(prim)));
        }
    }

    public <P, C> boolean has(NamespacedKey key, PersistentDataType<P, C> type) {
        if (key == null || type == null) return false;
        Object v = raw.get(key);
        return v != null && type.getPrimitiveType().isInstance(v);
    }

    public boolean has(NamespacedKey key) {
        return key != null && raw.containsKey(key);
    }

    @SuppressWarnings("unchecked")
    public <P, C> C get(NamespacedKey key, PersistentDataType<P, C> type) {
        if (key == null || type == null) return null;
        Object v = raw.get(key);
        if (v == null || !type.getPrimitiveType().isInstance(v)) return null;
        return type.fromPrimitive((P) v, adapterContext);
    }

    public <P, C> C getOrDefault(NamespacedKey key, PersistentDataType<P, C> type, C defaultValue) {
        C val = get(key, type);
        return val != null ? val : defaultValue;
    }

    public Set<NamespacedKey> getKeys() {
        return Collections.unmodifiableSet(raw.keySet());
    }

    public void remove(NamespacedKey key) {
        if (key == null) return;
        raw.remove(key);
        String sc = this.scope;
        if (sc != null) {
            NativeBridge.pushAction(RineJson.action("set_pdc_entry", "scope", sc, "key", key.toString()));
        }
    }

    public boolean isEmpty() {
        return raw.isEmpty();
    }

    public void copyTo(PersistentDataContainer other, boolean replace) {
        if (other == null) return;
        for (Map.Entry<NamespacedKey, Object> e : raw.entrySet()) {
            if (!replace && other.has(e.getKey())) continue;
            Object v = e.getValue();
            if (v instanceof String s) other.set(e.getKey(), PersistentDataType.STRING, s);
            else if (v instanceof Integer i) other.set(e.getKey(), PersistentDataType.INTEGER, i);
            else if (v instanceof Long l) other.set(e.getKey(), PersistentDataType.LONG, l);
            else if (v instanceof Double d) other.set(e.getKey(), PersistentDataType.DOUBLE, d);
            else if (v instanceof Float f) other.set(e.getKey(), PersistentDataType.FLOAT, f);
            else if (v instanceof Byte b) other.set(e.getKey(), PersistentDataType.BYTE, b);
            else if (v instanceof Short s) other.set(e.getKey(), PersistentDataType.SHORT, s);
            else if (v instanceof byte[] ba) other.set(e.getKey(), PersistentDataType.BYTE_ARRAY, ba.clone());
            else if (v instanceof int[] ia) other.set(e.getKey(), PersistentDataType.INTEGER_ARRAY, ia.clone());
            else if (v instanceof long[] la) other.set(e.getKey(), PersistentDataType.LONG_ARRAY, la.clone());
            else if (v instanceof PersistentDataContainer nested) other.set(e.getKey(), PersistentDataType.TAG_CONTAINER, nested);
        }
    }

    public PersistentDataAdapterContext getAdapterContext() {
        return adapterContext;
    }
}
