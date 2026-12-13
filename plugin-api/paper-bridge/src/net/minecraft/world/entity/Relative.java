package net.minecraft.world.entity;

import io.netty.buffer.ByteBuf;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;

import java.util.EnumSet;
import java.util.Set;

/** Vanilla 26.3 `net.minecraft.world.entity.Relative`. */
public enum Relative {
    X(0),
    Y(1),
    Z(2),
    Y_ROT(3),
    X_ROT(4),
    DELTA_X(5),
    DELTA_Y(6),
    DELTA_Z(7),
    ROTATE_DELTA(8);

    public static final Set<Relative> ALL = Set.of(values());
    public static final Set<Relative> ROTATION = Set.of(X_ROT, Y_ROT);
    public static final Set<Relative> DELTA = Set.of(DELTA_X, DELTA_Y, DELTA_Z, ROTATE_DELTA);
    public static final StreamCodec<ByteBuf, Set<Relative>> SET_STREAM_CODEC = StreamCodec.of(
        (buf, set) -> new FriendlyByteBuf(buf).writeInt(pack(set)),
        buf -> unpack(new FriendlyByteBuf(buf).readInt())
    );

    private final int bit;

    Relative(int bit) {
        this.bit = bit;
    }

    public int getMask() {
        return 1 << bit;
    }

    public boolean isSet(int value) {
        return (value & getMask()) == getMask();
    }

    public static Set<Relative> unpack(int value) {
        Set<Relative> result = EnumSet.noneOf(Relative.class);
        for (Relative r : values()) {
            if (r.isSet(value)) result.add(r);
        }
        return result;
    }

    public static int pack(Set<Relative> set) {
        int result = 0;
        if (set != null) {
            for (Relative r : set) {
                result |= r.getMask();
            }
        }
        return result;
    }
}
