package net.minecraft.world.entity;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;
import net.minecraft.world.phys.Vec3;

/** Vanilla 26.3 `net.minecraft.world.entity.PositionMoveRotation`. */
public record PositionMoveRotation(Vec3 position, Vec3 deltaMovement, float yRot, float xRot) {
    public static final StreamCodec<FriendlyByteBuf, PositionMoveRotation> STREAM_CODEC = StreamCodec.of(
        (buf, val) -> {
            Vec3.STREAM_CODEC.encode(buf.unwrap(), val.position());
            Vec3.STREAM_CODEC.encode(buf.unwrap(), val.deltaMovement());
            buf.writeFloat(val.yRot());
            buf.writeFloat(val.xRot());
        },
        buf -> new PositionMoveRotation(
            Vec3.STREAM_CODEC.decode(buf.unwrap()),
            Vec3.STREAM_CODEC.decode(buf.unwrap()),
            buf.readFloat(),
            buf.readFloat()
        )
    );

    public static PositionMoveRotation of(Entity entity) {
        return new PositionMoveRotation(
            new Vec3(entity.getX(), entity.getY(), entity.getZ()),
            entity.getDeltaMovement(),
            entity.getYRot(),
            entity.getXRot()
        );
    }

    public PositionMoveRotation withRotation(float yRot, float xRot) {
        return new PositionMoveRotation(this.position, this.deltaMovement, yRot, xRot);
    }
}
