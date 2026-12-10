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

    public RinePersistentDataContainer() {
        this.adapterContext = () -> new RinePersistentDataContainer().asBukkit();
        this.bukkit = Proxies.implement(PersistentDataContainer.class, this);
    }

    public PersistentDataContainer asBukkit() {
        return bukkit;
    }

    public <P, C> void set(NamespacedKey key, PersistentDataType<P, C> type, C value) {
        if (key == null || type == null || value == null) return;
        raw.put(key, type.toPrimitive(value, adapterContext));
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
        if (key != null) raw.remove(key);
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
