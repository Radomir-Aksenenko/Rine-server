package net.minecraft.resources;

import io.netty.buffer.ByteBuf;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;

import java.util.Objects;

/** Vanilla 26.3 `net.minecraft.resources.Identifier`. */
public final class Identifier implements Comparable<Identifier> {
    public static final String DEFAULT_NAMESPACE = "minecraft";
    public static final StreamCodec<ByteBuf, Identifier> STREAM_CODEC = StreamCodec.of(
        (buf, id) -> new FriendlyByteBuf(buf).writeUtf(id.toString()),
        buf -> parse(new FriendlyByteBuf(buf).readUtf())
    );

    private final String namespace;
    private final String path;

    public Identifier(String namespace, String path) {
        this.namespace = (namespace == null || namespace.isEmpty()) ? DEFAULT_NAMESPACE : namespace;
        this.path = path == null ? "" : path;
    }

    public static Identifier parse(String raw) {
        if (raw == null) return new Identifier(DEFAULT_NAMESPACE, "");
        int idx = raw.indexOf(':');
        if (idx < 0) return new Identifier(DEFAULT_NAMESPACE, raw);
        return new Identifier(raw.substring(0, idx), raw.substring(idx + 1));
    }

    public static Identifier tryParse(String raw) {
        return (raw == null || raw.isEmpty()) ? null : parse(raw);
    }

    public static Identifier fromNamespaceAndPath(String namespace, String path) {
        return new Identifier(namespace, path);
    }

    public static Identifier withDefaultNamespace(String path) {
        return new Identifier(DEFAULT_NAMESPACE, path);
    }

    public String getNamespace() { return namespace; }
    public String getPath() { return path; }

    @Override
    public String toString() { return namespace + ":" + path; }

    @Override
    public boolean equals(Object o) {
        return this == o || (o instanceof Identifier r && namespace.equals(r.namespace) && path.equals(r.path));
    }

    @Override
    public int hashCode() { return Objects.hash(namespace, path); }

    @Override
    public int compareTo(Identifier o) {
        int c = path.compareTo(o.path);
        return c != 0 ? c : namespace.compareTo(o.namespace);
    }
}
