package org.bukkit;

import java.util.Objects;

public final class NamespacedKey {
    public static final String MINECRAFT = "minecraft";
    private final String namespace;
    private final String key;

    public NamespacedKey(String namespace, String key) {
        this.namespace = Objects.requireNonNull(namespace).toLowerCase();
        this.key = Objects.requireNonNull(key).toLowerCase();
    }

    public static NamespacedKey minecraft(String key) { return new NamespacedKey(MINECRAFT, key); }
    public String getNamespace() { return namespace; }
    public String getKey() { return key; }
    @Override public String toString() { return namespace + ":" + key; }
    @Override public boolean equals(Object o) { return o instanceof NamespacedKey k && namespace.equals(k.namespace) && key.equals(k.key); }
    @Override public int hashCode() { return Objects.hash(namespace, key); }
}
