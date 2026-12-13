package net.minecraft.network.codec;

import java.util.function.Function;

public interface StreamCodec<B, V> extends StreamDecoder<B, V>, StreamEncoder<B, V> {
    @FunctionalInterface
    interface StreamMemberEncoder<O, T> {
        void encode(T value, O buf);
    }

    static <B, V> StreamCodec<B, V> of(final StreamEncoder<B, V> encoder, final StreamDecoder<B, V> decoder) {
        return new StreamCodec<>() {
            @Override
            public V decode(final B buf) {
                return decoder.decode(buf);
            }

            @Override
            public void encode(final B buf, final V value) {
                encoder.encode(buf, value);
            }
        };
    }

    static <B, V> StreamCodec<B, V> ofMember(final StreamMemberEncoder<B, V> encoder, final StreamDecoder<B, V> decoder) {
        return new StreamCodec<>() {
            @Override
            public V decode(final B buf) {
                return decoder.decode(buf);
            }

            @Override
            public void encode(final B buf, final V value) {
                encoder.encode(value, buf);
            }
        };
    }

    static <B, V> StreamCodec<B, V> unit(final V value) {
        return new StreamCodec<>() {
            @Override
            public V decode(final B buf) {
                return value;
            }

            @Override
            public void encode(final B buf, final V val) {
            }
        };
    }

    default <O> StreamCodec<B, O> map(final Function<? super V, ? extends O> to, final Function<? super O, ? extends V> from) {
        StreamCodec<B, V> self = this;
        return new StreamCodec<>() {
            @Override
            public O decode(final B buf) {
                return to.apply(self.decode(buf));
            }

            @Override
            public void encode(final B buf, final O value) {
                self.encode(buf, from.apply(value));
            }
        };
    }
}
