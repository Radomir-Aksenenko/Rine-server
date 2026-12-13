package net.minecraft.world.entity;

import io.netty.buffer.ByteBuf;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;

/** Vanilla 26.3 `net.minecraft.world.entity.HumanoidArm`. */
public enum HumanoidArm {
    LEFT(0, "left"),
    RIGHT(1, "right");

    public static final StreamCodec<ByteBuf, HumanoidArm> STREAM_CODEC = StreamCodec.of(
        (buf, arm) -> new FriendlyByteBuf(buf).writeVarInt(arm.id),
        buf -> new FriendlyByteBuf(buf).readVarInt() == 0 ? LEFT : RIGHT
    );

    private final int id;
    private final String name;

    HumanoidArm(int id, String name) {
        this.id = id;
        this.name = name;
    }

    public int getId() { return id; }
    public HumanoidArm getOpposite() { return this == LEFT ? RIGHT : LEFT; }
    public String getSerializedName() { return name; }
}
