package net.minecraft.server.level;

import net.minecraft.core.BlockPos;
import net.minecraft.server.MinecraftServer;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import rine.paper.NativeBridge;
import rine.paper.RineJson;
import rine.paper.RineWorld;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Vanilla 26.3 `net.minecraft.server.level.ServerLevel`.
 * Exposes chunk sections (`LevelChunk` / `LevelChunkSection`) for FAWE,
 * entity registry for Citizens, and direct Rust NativeBridge bulk mutations.
 */
public class ServerLevel {
    private final MinecraftServer server;
    private final RineWorld rineWorld;
    private final Map<Long, LevelChunk> chunkCache = new ConcurrentHashMap<>();
    private final Map<Integer, Entity> entities = new ConcurrentHashMap<>();

    public ServerLevel(MinecraftServer server, RineWorld rineWorld) {
        this.server = server;
        this.rineWorld = rineWorld;
    }

    public MinecraftServer getServer() { return server; }
    public String dimensionKey() { return rineWorld.getDimKey(); }
    public org.bukkit.World getWorld() { return rineWorld.asBukkit(); }

    public LevelChunk getChunk(int cx, int cz) {
        long key = ChunkPos.asLong(cx, cz);
        return chunkCache.computeIfAbsent(key, k -> new LevelChunk(this, new ChunkPos(cx, cz)));
    }

    public LevelChunk getChunk(int cx, int cz, ChunkStatus status, boolean load) {
        return getChunk(cx, cz);
    }

    public LevelChunk getChunkAt(BlockPos pos) {
        return getChunk(pos.getX() >> 4, pos.getZ() >> 4);
    }

    public BlockState getBlockState(BlockPos pos) {
        return getChunkAt(pos).getBlockState(pos);
    }

    public boolean setBlock(BlockPos pos, BlockState state, int flags) {
        getChunkAt(pos).setBlockState(pos, state, false);
        NativeBridge.pushAction(RineJson.action(
            "set_block_in",
            "dim", rineWorld.getDimKey(),
            "x", pos.getX(), "y", pos.getY(), "z", pos.getZ(),
            "block", state.getSpec()
        ));
        return true;
    }

    /** Fast FAWE-style bulk block write using binary JNI `nativeSetBlocksBulk`. */
    public void setBlocksBulk(int[] xyz, short[] stateIds, boolean notifyClients) {
        NativeBridge.setBlocksBulk(rineWorld.getDimKey(), xyz, stateIds, notifyClients);
    }

    public boolean addFreshEntity(Entity entity) {
        if (entity == null) return false;
        entities.put(entity.getId(), entity);
        return true;
    }

    public Entity getEntity(int id) {
        return entities.get(id);
    }

    public void removeEntity(int id) {
        Entity e = entities.remove(id);
        if (e != null) e.discard();
    }

    public List<ServerPlayer> players() {
        List<ServerPlayer> out = new ArrayList<>();
        for (ServerPlayer sp : server.getPlayerList().getPlayers()) {
            if (sp.serverLevel() == this) out.add(sp);
        }
        return out;
    }
}
