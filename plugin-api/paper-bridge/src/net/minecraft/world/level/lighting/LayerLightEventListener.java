package net.minecraft.world.level.lighting;

import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.chunk.DataLayer;
import rine.paper.NativeBridge;

/** Vanilla 26.3 `net.minecraft.world.level.lighting.LayerLightEventListener`. */
public interface LayerLightEventListener extends LightEventListener {
    DataLayer getDataLayerData(SectionPos pos);
    int getLightValue(BlockPos pos);

    enum Empty implements LayerLightEventListener {
        INSTANCE;

        @Override public DataLayer getDataLayerData(SectionPos pos) { return null; }
        @Override public int getLightValue(BlockPos pos) { return 0; }
        @Override public void checkBlock(BlockPos pos) {}
        @Override public boolean hasLightWork() { return false; }
        @Override public int runLightUpdates() { return 0; }
        @Override public void updateSectionStatus(SectionPos pos, boolean sectionEmpty) {}
        @Override public void setLightEnabled(ChunkPos pos, boolean enable) {}
        @Override public void propagateLightSources(ChunkPos pos) {}
    }

    final class NativeLayerListener implements LayerLightEventListener {
        private final String dimKey;
        private final boolean sky;

        public NativeLayerListener(String dimKey, LightLayer layer) {
            this.dimKey = dimKey;
            this.sky = layer == LightLayer.SKY;
        }

        @Override
        public DataLayer getDataLayerData(SectionPos pos) {
            byte[] raw = NativeBridge.getSectionLight(dimKey, pos.x(), pos.y(), pos.z(), sky);
            return raw != null && raw.length == DataLayer.SIZE ? new DataLayer(raw) : null;
        }

        @Override
        public int getLightValue(BlockPos pos) {
            DataLayer dl = getDataLayerData(SectionPos.of(pos));
            return dl == null ? 0 : dl.get(pos.getX() & 15, pos.getY() & 15, pos.getZ() & 15);
        }

        @Override public void checkBlock(BlockPos pos) {}
        @Override public boolean hasLightWork() { return false; }
        @Override public int runLightUpdates() { return 0; }
        @Override public void updateSectionStatus(SectionPos pos, boolean sectionEmpty) {}
        @Override public void setLightEnabled(ChunkPos pos, boolean enable) {}
        @Override public void propagateLightSources(ChunkPos pos) {}
    }
}
