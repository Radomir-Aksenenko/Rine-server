package net.minecraft.world.level.chunk;

import net.minecraft.world.level.biome.BiomeSource;
import net.minecraft.world.level.biome.Climate;
import net.minecraft.world.level.biome.MultiNoiseBiomeSource;

import java.util.concurrent.CompletableFuture;

/** Vanilla 26.3 `net.minecraft.world.level.chunk.ChunkGenerator`. */
public class ChunkGenerator {
    protected final BiomeSource biomeSource;
    private final int minY;
    private final int genDepth;
    private final int seaLevel;

    public ChunkGenerator(BiomeSource biomeSource) {
        this(biomeSource, -64, 384, 63);
    }

    public ChunkGenerator(String dimKey, int minY, int genDepth, int seaLevel) {
        this(new MultiNoiseBiomeSource(dimKey), minY, genDepth, seaLevel);
    }

    public ChunkGenerator(BiomeSource biomeSource, int minY, int genDepth, int seaLevel) {
        this.biomeSource = biomeSource;
        this.minY = minY;
        this.genDepth = genDepth;
        this.seaLevel = seaLevel;
    }

    public BiomeSource getBiomeSource() { return biomeSource; }
    public int getMinY() { return minY; }
    public int getGenDepth() { return genDepth; }
    public int getSeaLevel() { return seaLevel; }

    public CompletableFuture<ChunkAccess> createBiomes(Climate.Sampler sampler, ChunkAccess chunk) {
        chunk.fillBiomesFromNoise(biomeSource.createResolver(sampler), sampler);
        return CompletableFuture.completedFuture(chunk);
    }
}
