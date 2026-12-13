package net.minecraft.world.entity;

import io.netty.buffer.ByteBuf;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;

/** Vanilla 26.3 `net.minecraft.world.entity.Pose`. */
public enum Pose {
    STANDING(0, "standing"),
    FALL_FLYING(1, "fall_flying"),
    SLEEPING(2, "sleeping"),
    SWIMMING(3, "swimming"),
    SPIN_ATTACK(4, "spin_attack"),
    CROUCHING(5, "crouching"),
    LONG_JUMPING(6, "long_jumping"),
    DYING(7, "dying"),
    CROAKING(8, "croaking"),
    USING_TONGUE(9, "using_tongue"),
    SITTING(10, "sitting"),
    ROARING(11, "roaring"),
    SNIFFING(12, "sniffing"),
    EMERGING(13, "emerging"),
    DIGGING(14, "digging"),
    SLIDING(15, "sliding"),
    SHOOTING(16, "shooting"),
    INHALING(17, "inhaling");

    private static final Pose[] BY_ID = values();
    public static final StreamCodec<ByteBuf, Pose> STREAM_CODEC = StreamCodec.of(
        (buf, pose) -> new FriendlyByteBuf(buf).writeVarInt(pose.id()),
        buf -> {
            int id = new FriendlyByteBuf(buf).readVarInt();
            return (id >= 0 && id < BY_ID.length) ? BY_ID[id] : STANDING;
        }
    );

    private final int id;
    private final String name;

    Pose(int id, String name) {
        this.id = id;
        this.name = name;
    }

    public int id() { return id; }
    public String getSerializedName() { return name; }
}
