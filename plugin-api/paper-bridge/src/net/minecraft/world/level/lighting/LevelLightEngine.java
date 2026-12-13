package net.minecraft.world.level.lighting;

import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.chunk.DataLayer;
import rine.paper.NativeBridge;

/** Vanilla 26.3 `net.minecraft.world.level.lighting.LevelLightEngine` backed by Rine's NativeBridge. */
public class LevelLightEngine implements LightEventListener {
    public static final int LIGHT_SECTION_PADDING = 1;
    public static final LevelLightEngine EMPTY = new LevelLightEngine("minecraft:overworld", false, false);

    protected final String dimKey;
    private final LayerLightEventListener skyListener;
    private final LayerLightEventListener blockListener;

    public LevelLightEngine(String dimKey, boolean hasBlockLight, boolean hasSkyLight) {
        this.dimKey = dimKey == null ? "minecraft:overworld" : dimKey;
        this.skyListener = hasSkyLight ? new LayerLightEventListener.NativeLayerListener(this.dimKey, LightLayer.SKY) : LayerLightEventListener.Empty.INSTANCE;
        this.blockListener = hasBlockLight ? new LayerLightEventListener.NativeLayerListener(this.dimKey, LightLayer.BLOCK) : LayerLightEventListener.Empty.INSTANCE;
    }

    @Override
    public void checkBlock(BlockPos pos) {
        NativeBridge.relightChunks(dimKey, new long[] { ChunkPos.asLong(pos.getX() >> 4, pos.getZ() >> 4) }, true);
    }

    @Override
    public boolean hasLightWork() {
        return false;
    }

    @Override
    public int runLightUpdates() {
        return 0;
    }

    @Override
    public void updateSectionStatus(SectionPos pos, boolean sectionEmpty) {}

    @Override
    public void setLightEnabled(ChunkPos pos, boolean enable) {}

    @Override
    public void propagateLightSources(ChunkPos pos) {
        NativeBridge.relightChunks(dimKey, new long[] { pos.toLong() }, true);
    }

    public LayerLightEventListener getLayerListener(LightLayer layer) {
        return layer == LightLayer.BLOCK ? blockListener : skyListener;
    }

    public void queueSectionData(LightLayer layer, SectionPos pos, DataLayer data) {
        if (data == null) return;
        NativeBridge.setSectionLight(dimKey, pos.x(), pos.y(), pos.z(), layer == LightLayer.SKY, data.getData(), true);
    }

    public int getRawBrightness(BlockPos pos, int skyDampen) {
        int sky = Math.max(0, skyListener.getLightValue(pos) - skyDampen);
        int blk = blockListener.getLightValue(pos);
        return Math.max(blk, sky);
    }
}
