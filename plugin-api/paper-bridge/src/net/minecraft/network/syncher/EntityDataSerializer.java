package net.minecraft.network.syncher;

import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;

/** Vanilla 26.3 `net.minecraft.network.syncher.EntityDataSerializer`. */
public interface EntityDataSerializer<T> {
    StreamCodec<? super RegistryFriendlyByteBuf, T> codec();

    default EntityDataAccessor<T> createAccessor(int id) {
        return new EntityDataAccessor<>(id, this);
    }

    T copy(T value);

    static <T> EntityDataSerializer<T> forValueType(StreamCodec<? super RegistryFriendlyByteBuf, T> codec) {
        return (ForValueType<T>) () -> codec;
    }

    interface ForValueType<T> extends EntityDataSerializer<T> {
        @Override
        default T copy(T value) {
            return value;
        }
    }
}
