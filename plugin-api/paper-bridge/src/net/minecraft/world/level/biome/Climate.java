package net.minecraft.world.level.biome;

/** Vanilla 26.3 `net.minecraft.world.level.biome.Climate`. */
public final class Climate {
    private Climate() {}

    public record TargetPoint(long temperature, long humidity, long continentalness, long erosion, long depth, long weirdness) {}

    public interface Sampler {
        TargetPoint sample(int quartX, int quartY, int quartZ);
    }

    private static final Sampler EMPTY = (qx, qy, qz) -> new TargetPoint(0, 0, 0, 0, 0, 0);

    public static Sampler empty() {
        return EMPTY;
    }
}
