package net.minecraft.resources;

import java.util.Objects;

/** Vanilla-compatible `net.minecraft.resources.ResourceLocation` (interoperable with `Identifier`). */
public final class ResourceLocation implements Comparable<ResourceLocation> {
    public static final String DEFAULT_NAMESPACE = "minecraft";
    private final String namespace;
    private final String path;

    public ResourceLocation(String namespace, String path) {
        this.namespace = (namespace == null || namespace.isEmpty()) ? DEFAULT_NAMESPACE : namespace;
        this.path = path == null ? "" : path;
    }

    public static ResourceLocation parse(String raw) {
        if (raw == null) return new ResourceLocation(DEFAULT_NAMESPACE, "");
        int idx = raw.indexOf(':');
        if (idx < 0) return new ResourceLocation(DEFAULT_NAMESPACE, raw);
        return new ResourceLocation(raw.substring(0, idx), raw.substring(idx + 1));
    }

    public static ResourceLocation fromNamespaceAndPath(String namespace, String path) {
        return new ResourceLocation(namespace, path);
    }

    public static ResourceLocation withDefaultNamespace(String path) {
        return new ResourceLocation(DEFAULT_NAMESPACE, path);
    }

    public static ResourceLocation tryParse(String raw) {
        return raw == null || raw.isEmpty() ? null : parse(raw);
    }

    public static ResourceLocation fromIdentifier(Identifier id) {
        return id == null ? null : new ResourceLocation(id.getNamespace(), id.getPath());
    }

    public Identifier toIdentifier() {
        return new Identifier(namespace, path);
    }

    public String getNamespace() { return namespace; }
    public String getPath() { return path; }

    @Override
    public String toString() { return namespace + ":" + path; }

    @Override
    public boolean equals(Object o) {
        return this == o || (o instanceof ResourceLocation r && namespace.equals(r.namespace) && path.equals(r.path));
    }

    @Override
    public int hashCode() { return Objects.hash(namespace, path); }

    @Override
    public int compareTo(ResourceLocation o) {
        int c = path.compareTo(o.path);
        return c != 0 ? c : namespace.compareTo(o.namespace);
    }
}
