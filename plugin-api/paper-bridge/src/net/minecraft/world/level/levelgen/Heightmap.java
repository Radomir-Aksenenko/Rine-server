package net.minecraft.world.level.levelgen;

import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkAccess;
import rine.paper.NativeBridge;

/** Vanilla 26.3 `net.minecraft.world.level.levelgen.Heightmap` backed by Rine's NativeBridge. */
public class Heightmap {
    public enum Types {
        WORLD_SURFACE_WG(0, false),
        WORLD_SURFACE(0, true),
        OCEAN_FLOOR_WG(3, false),
        OCEAN_FLOOR(3, false),
        MOTION_BLOCKING(1, true),
        MOTION_BLOCKING_NO_LEAVES(2, true);

        final int nativeKind;
        final boolean sendToClient;

        Types(int nativeKind, boolean sendToClient) {
            this.nativeKind = nativeKind;
            this.sendToClient = sendToClient;
        }

        public boolean sendToClient() { return sendToClient; }
    }

    private final ChunkAccess chunk;
    private final Types type;
    private final int[] cached = new int[256];
    private boolean loaded = false;

    public Heightmap(ChunkAccess chunk, Types type) {
        this.chunk = chunk;
        this.type = type;
    }

    private void ensureLoaded() {
        if (loaded) return;
        loaded = true;
        int[] fromRust = NativeBridge.getHeightmap(chunk.dimensionKey(), chunk.getPos().x, chunk.getPos().z, type.nativeKind);
        if (fromRust != null && fromRust.length == 256) {
            System.arraycopy(fromRust, 0, cached, 0, 256);
        } else {
            int minY = chunk.getMinY();
            java.util.Arrays.fill(cached, minY);
        }
    }

    public int getFirstAvailable(int x, int z) {
        ensureLoaded();
        return cached[((z & 15) << 4) | (x & 15)];
    }

    public int getHighestTaken(int x, int z) {
        return getFirstAvailable(x, z) - 1;
    }

    public boolean update(int x, int y, int z, BlockState state) {
        ensureLoaded();
        int idx = ((z & 15) << 4) | (x & 15);
        int prev = cached[idx];
        if (y + 1 <= prev && state.isAir()) {
            return false;
        }
        if (!state.isAir() && y + 1 > prev) {
            cached[idx] = y + 1;
            return true;
        }
        return false;
    }

    public void setRawData(ChunkAccess chunk, Types type, long[] data) {
        // Ignored on Rine: heightmaps are maintained natively on Rust.
    }

    public void invalidate() {
        this.loaded = false;
    }
}
