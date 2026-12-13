package net.minecraft.world;

import io.netty.buffer.ByteBuf;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.HumanoidArm;

/** Vanilla 26.3 `net.minecraft.world.InteractionHand`. */
public enum InteractionHand {
    MAIN_HAND(0),
    OFF_HAND(1);

    public static final StreamCodec<ByteBuf, InteractionHand> STREAM_CODEC = StreamCodec.of(
        (buf, h) -> new FriendlyByteBuf(buf).writeVarInt(h.id),
        buf -> new FriendlyByteBuf(buf).readVarInt() == 1 ? OFF_HAND : MAIN_HAND
    );

    private final int id;

    InteractionHand(int id) {
        this.id = id;
    }

    public int getId() { return id; }

    public HumanoidArm asArm(HumanoidArm mainArm) {
        return this == MAIN_HAND ? mainArm : mainArm.getOpposite();
    }

    public EquipmentSlot asEquipmentSlot() {
        return this == MAIN_HAND ? EquipmentSlot.MAINHAND : EquipmentSlot.OFFHAND;
    }
}
