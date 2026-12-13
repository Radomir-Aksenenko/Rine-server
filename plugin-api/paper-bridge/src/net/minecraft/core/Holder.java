package net.minecraft.core;

import net.minecraft.resources.ResourceKey;

import java.util.Objects;
import java.util.Optional;

/** Vanilla 26.3 `net.minecraft.core.Holder`. */
public interface Holder<T> {
    T value();

    default boolean isBound() {
        return true;
    }

    default Optional<ResourceKey<T>> unwrapKey() {
        return Optional.empty();
    }

    static <T> Holder<T> direct(final T value) {
        return new Direct<>(value);
    }

    record Direct<T>(T value) implements Holder<T> {}

    class Reference<T> implements Holder<T> {
        private final ResourceKey<T> key;
        private T value;

        public Reference(T value) {
            this(null, value);
        }

        public Reference(ResourceKey<T> key, T value) {
            this.key = key;
            this.value = value;
        }

        public static <T> Reference<T> createStandAlone(Object owner, ResourceKey<T> key) {
            return new Reference<>(key, null);
        }

        public void bindValue(T value) {
            this.value = value;
        }

        @Override
        public T value() {
            return value;
        }

        @Override
        public boolean isBound() {
            return value != null;
        }

        @Override
        public Optional<ResourceKey<T>> unwrapKey() {
            return Optional.ofNullable(key);
        }

        public ResourceKey<T> key() {
            return key;
        }

        @Override
        public boolean equals(Object o) {
            if (this == o) return true;
            if (!(o instanceof Holder<?> other)) return false;
            if (key != null && other.unwrapKey().isPresent()) {
                return key.equals(other.unwrapKey().get());
            }
            return Objects.equals(value, other.value());
        }

        @Override
        public int hashCode() {
            return key != null ? key.hashCode() : Objects.hashCode(value);
        }
    }
}
