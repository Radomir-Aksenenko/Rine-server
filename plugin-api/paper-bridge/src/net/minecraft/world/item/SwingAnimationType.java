package net.minecraft.world.item;

import io.netty.buffer.ByteBuf;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;

/** Vanilla 26.3 `net.minecraft.world.item.SwingAnimationType`. */
public enum SwingAnimationType {
    NONE(0, "none"),
    WHACK(1, "whack"),
    STAB(2, "stab");

    private static final SwingAnimationType[] BY_ID = values();
    public static final StreamCodec<ByteBuf, SwingAnimationType> STREAM_CODEC = StreamCodec.of(
        (buf, t) -> new FriendlyByteBuf(buf).writeVarInt(t.id),
        buf -> {
            int id = new FriendlyByteBuf(buf).readVarInt();
            return (id >= 0 && id < BY_ID.length) ? BY_ID[id] : NONE;
        }
    );

    private final int id;
    private final String name;

    SwingAnimationType(int id, String name) {
        this.id = id;
        this.name = name;
    }

    public int getId() { return id; }
    public String getSerializedName() { return name; }
}
