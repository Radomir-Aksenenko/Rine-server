package net.minecraft.world.item.component;

import io.netty.buffer.ByteBuf;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;
import net.minecraft.world.item.SwingAnimationType;

/** Vanilla 26.3 `net.minecraft.world.item.component.SwingAnimation`. */
public record SwingAnimation(SwingAnimationType type, int duration) {
    public static final SwingAnimation DEFAULT = new SwingAnimation(SwingAnimationType.WHACK, 6);
    public static final StreamCodec<ByteBuf, SwingAnimation> STREAM_CODEC = StreamCodec.of(
        (buf, anim) -> {
            FriendlyByteBuf f = new FriendlyByteBuf(buf);
            f.writeVarInt(anim.type().getId());
            f.writeVarInt(anim.duration());
        },
        buf -> {
            FriendlyByteBuf f = new FriendlyByteBuf(buf);
            return new SwingAnimation(SwingAnimationType.STREAM_CODEC.decode(buf), f.readVarInt());
        }
    );
}
