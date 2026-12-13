package net.minecraft.world.level.lighting;

import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;
import net.minecraft.world.level.ChunkPos;

/** Vanilla 26.3 `net.minecraft.world.level.lighting.LightEventListener`. */
public interface LightEventListener {
    void checkBlock(BlockPos pos);
    boolean hasLightWork();
    int runLightUpdates();
    void updateSectionStatus(SectionPos pos, boolean sectionEmpty);
    void setLightEnabled(ChunkPos pos, boolean enable);
    void propagateLightSources(ChunkPos pos);
}
