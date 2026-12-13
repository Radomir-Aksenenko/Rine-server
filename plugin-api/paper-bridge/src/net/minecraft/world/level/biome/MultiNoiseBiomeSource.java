package net.minecraft.world.level.biome;

import net.minecraft.core.Holder;

import java.util.Set;

/** Vanilla 26.3 `net.minecraft.world.level.biome.MultiNoiseBiomeSource`. */
public class MultiNoiseBiomeSource extends BiomeSource {
    public MultiNoiseBiomeSource(String dimKey) {
        super(dimKey);
    }

    @Override
    public Set<Holder<Biome>> possibleBiomes() {
        return Set.of(Biome.PLAINS);
    }
}
