package net.minecraft.world.level;

import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.levelgen.Heightmap;

/** Vanilla 26.3 `net.minecraft.world.level.LevelReader`. */
public interface LevelReader extends BlockGetter {
    ChunkAccess getChunk(int cx, int cz, ChunkStatus status, boolean load);
    int getHeight(Heightmap.Types type, int x, int z);
    Holder<Biome> getNoiseBiome(int quartX, int quartY, int quartZ);

    default Holder<Biome> getBiome(BlockPos pos) {
        return getNoiseBiome(pos.getX() >> 2, pos.getY() >> 2, pos.getZ() >> 2);
    }

    default ChunkAccess getChunk(int cx, int cz) {
        return getChunk(cx, cz, ChunkStatus.FULL, true);
    }
}
