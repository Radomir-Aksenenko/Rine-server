package net.minecraft.world.level.biome;

import net.minecraft.core.Holder;

/** Vanilla 26.3 `net.minecraft.world.level.biome.BiomeResolver`. */
@FunctionalInterface
public interface BiomeResolver {
    Holder<Biome> getNoiseBiome(int quartX, int quartY, int quartZ);
}
