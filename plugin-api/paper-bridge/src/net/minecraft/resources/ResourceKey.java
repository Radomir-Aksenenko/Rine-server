package net.minecraft.resources;

import net.minecraft.core.Registry;

import java.util.Objects;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ConcurrentMap;

/** Vanilla 26.3 `net.minecraft.resources.ResourceKey`. */
public final class ResourceKey<T> {
    private record InternKey(Identifier registry, Identifier location) {}
    private static final ConcurrentMap<InternKey, ResourceKey<?>> VALUES = new ConcurrentHashMap<>();
    private static final Identifier ROOT_REGISTRY = Identifier.withDefaultNamespace("root");

    private final Identifier registryName;
    private final Identifier location;

    private ResourceKey(Identifier registryName, Identifier location) {
        this.registryName = registryName;
        this.location = location;
    }

    @SuppressWarnings("unchecked")
    private static <T> ResourceKey<T> create(Identifier registryName, Identifier location) {
        return (ResourceKey<T>) VALUES.computeIfAbsent(
            new InternKey(registryName, location),
            k -> new ResourceKey<>(k.registry(), k.location())
        );
    }

    public static <T> ResourceKey<T> create(ResourceKey<? extends Registry<T>> registryKey, Identifier location) {
        return create(registryKey.location(), location);
    }

    public static <T> ResourceKey<T> create(ResourceKey<? extends Registry<T>> registryKey, ResourceLocation location) {
        return create(registryKey.location(), location.toIdentifier());
    }

    public static <T> ResourceKey<Registry<T>> createRegistryKey(Identifier location) {
        return create(ROOT_REGISTRY, location);
    }

    public static <T> ResourceKey<Registry<T>> createRegistryKey(ResourceLocation location) {
        return create(ROOT_REGISTRY, location.toIdentifier());
    }

    public Identifier location() {
        return location;
    }

    public Identifier registry() {
        return registryName;
    }

    @Override
    public boolean equals(Object o) {
        return this == o || (o instanceof ResourceKey<?> k && registryName.equals(k.registryName) && location.equals(k.location));
    }

    @Override
    public int hashCode() {
        return Objects.hash(registryName, location);
    }

    @Override
    public String toString() {
        return "ResourceKey[" + registryName + " / " + location + "]";
    }
}
