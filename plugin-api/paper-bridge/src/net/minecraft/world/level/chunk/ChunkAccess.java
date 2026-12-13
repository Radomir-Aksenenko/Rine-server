package net.minecraft.world.level.chunk;

import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.QuartPos;
import net.minecraft.world.level.BlockGetter;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.BiomeResolver;
import net.minecraft.world.level.biome.Climate;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.levelgen.Heightmap;

import java.util.EnumMap;
import java.util.Map;

/** Vanilla 26.3 `net.minecraft.world.level.chunk.ChunkAccess`. */
public abstract class ChunkAccess implements BlockGetter, LevelHeightAccessor {
    protected final ChunkPos chunkPos;
    protected final String dimKey;
    protected final int minSectionY;
    protected final LevelChunkSection[] sections;
    protected final Map<Heightmap.Types, Heightmap> heightmaps = new EnumMap<>(Heightmap.Types.class);
    protected volatile boolean unsaved = false;
    private volatile boolean isLightCorrect = true;

    protected ChunkAccess(String dimKey, ChunkPos chunkPos, int minSectionY, int sectionCount) {
        this.dimKey = dimKey == null ? "minecraft:overworld" : dimKey;
        this.chunkPos = chunkPos;
        this.minSectionY = minSectionY;
        this.sections = new LevelChunkSection[sectionCount];
        for (int i = 0; i < sectionCount; i++) {
            this.sections[i] = new LevelChunkSection(this.dimKey, chunkPos.x, minSectionY + i, chunkPos.z);
        }
    }

    public String dimensionKey() { return dimKey; }
    public ChunkPos getPos() { return chunkPos; }
    public LevelChunkSection[] getSections() { return sections; }

    @Override
    public int getMinY() {
        return minSectionY << 4;
    }

    @Override
    public int getHeight() {
        return sections.length << 4;
    }

    @Override
    public int getSectionsCount() {
        return sections.length;
    }

    @Override
    public int getMinSectionY() {
        return minSectionY;
    }

    public LevelChunkSection getSection(int index) {
        return sections[index];
    }

    public abstract ChunkStatus getPersistedStatus();
    public abstract BlockState setBlockState(BlockPos pos, BlockState state, boolean isMoving);

    public Heightmap getOrCreateHeightmapUnprimed(Heightmap.Types type) {
        return heightmaps.computeIfAbsent(type, t -> new Heightmap(this, t));
    }

    public int getHeight(Heightmap.Types type, int x, int z) {
        return getOrCreateHeightmapUnprimed(type).getFirstAvailable(x & 15, z & 15);
    }

    public Holder<Biome> getNoiseBiome(int quartX, int quartY, int quartZ) {
        int qMin = QuartPos.fromBlock(getMinY());
        int qMax = qMin + QuartPos.fromBlock(getHeight()) - 1;
        int clamped = Math.max(qMin, Math.min(qMax, quartY));
        int idx = QuartPos.toSection(clamped) - minSectionY;
        if (idx < 0 || idx >= sections.length) return Biome.PLAINS;
        return sections[idx].getNoiseBiome(quartX & 3, clamped & 3, quartZ & 3);
    }

    public void setNoiseBiome(int quartX, int quartY, int quartZ, Holder<Biome> biome) {
        int qMin = QuartPos.fromBlock(getMinY());
        int qMax = qMin + QuartPos.fromBlock(getHeight()) - 1;
        int clamped = Math.max(qMin, Math.min(qMax, quartY));
        int idx = QuartPos.toSection(clamped) - minSectionY;
        if (idx >= 0 && idx < sections.length) {
            sections[idx].setNoiseBiome(quartX & 3, clamped & 3, quartZ & 3, biome);
            markUnsaved();
        }
    }

    public void fillBiomesFromNoise(BiomeResolver resolver, Climate.Sampler sampler) {
        int qx = QuartPos.fromBlock(chunkPos.getMinBlockX());
        int qz = QuartPos.fromBlock(chunkPos.getMinBlockZ());
        for (int i = 0; i < sections.length; i++) {
            int qy = QuartPos.fromSection(minSectionY + i);
            sections[i].fillBiomesFromNoise(resolver, sampler, qx, qy, qz);
        }
        markUnsaved();
    }

    public boolean isLightCorrect() { return isLightCorrect; }
    public void setLightCorrect(boolean lightCorrect) { this.isLightCorrect = lightCorrect; }
    public void markUnsaved() { this.unsaved = true; }
    public boolean isUnsaved() { return unsaved; }

    public void flushSections(boolean notifyClients) {
        for (LevelChunkSection sec : sections) {
            sec.flush(notifyClients);
        }
        unsaved = false;
    }
}
