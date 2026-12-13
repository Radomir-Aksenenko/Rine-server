package net.minecraft.world.level.biome;

import net.minecraft.core.Holder;

import java.util.Set;

/** Vanilla 26.3 `net.minecraft.world.level.biome.FixedBiomeSource`. */
public class FixedBiomeSource extends BiomeSource {
    private final Holder<Biome> biome;

    public FixedBiomeSource(Holder<Biome> biome) {
        this.biome = biome != null ? biome : Biome.PLAINS;
    }

    @Override
    public Set<Holder<Biome>> possibleBiomes() {
        return Set.of(biome);
    }

    @Override
    public Holder<Biome> getNoiseBiome(int quartX, int quartY, int quartZ, Climate.Sampler sampler) {
        return biome;
    }
}
