package net.minecraft.world.phys;

import io.netty.buffer.ByteBuf;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;

/** Vanilla 26.3 `net.minecraft.world.phys.Vec3`. */
public class Vec3 {
    public static final Vec3 ZERO = new Vec3(0.0, 0.0, 0.0);
    public static final StreamCodec<ByteBuf, Vec3> STREAM_CODEC = StreamCodec.of(
        (buf, v) -> {
            FriendlyByteBuf f = new FriendlyByteBuf(buf);
            f.writeDouble(v.x);
            f.writeDouble(v.y);
            f.writeDouble(v.z);
        },
        buf -> {
            FriendlyByteBuf f = new FriendlyByteBuf(buf);
            return new Vec3(f.readDouble(), f.readDouble(), f.readDouble());
        }
    );

    public final double x;
    public final double y;
    public final double z;

    public Vec3(double x, double y, double z) {
        this.x = x;
        this.y = y;
        this.z = z;
    }

    public double x() { return x; }
    public double y() { return y; }
    public double z() { return z; }

    public Vec3 add(double dx, double dy, double dz) {
        return new Vec3(x + dx, y + dy, z + dz);
    }

    public Vec3 scale(double factor) {
        return new Vec3(x * factor, y * factor, z * factor);
    }

    public double lengthSqr() {
        return x * x + y * y + z * z;
    }
}
