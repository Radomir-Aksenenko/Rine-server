package net.minecraft.server.level;

import net.minecraft.core.BlockPos;
import net.minecraft.server.MinecraftServer;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.WorldGenLevel;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkGenerator;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.entity.LevelEntityGetter;
import net.minecraft.world.level.entity.PersistentEntitySectionManager;
import org.bukkit.craftbukkit.CraftWorld;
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
 * `entityManager` (`PersistentEntitySectionManager`) for GSit/Citizens, and direct Rust NativeBridge bulk mutations.
 */
public class ServerLevel extends Level implements WorldGenLevel {
    private static final int MAX_CHUNK_CACHE_SIZE = 256;

    private final MinecraftServer server;
    private final RineWorld rineWorld;
    private final ServerChunkCache chunkSource;
    private final Map<Long, LevelChunk> chunkCache = new ConcurrentHashMap<>();
    private final Map<Integer, Entity> entities = new ConcurrentHashMap<>();
    private final PersistentEntitySectionManager<Entity> entityManager = new PersistentEntitySectionManager<>(this::registerEntityDirect);
    private volatile CraftWorld craftWorld;

    public ServerLevel(MinecraftServer server, RineWorld rineWorld) {
        super(rineWorld != null ? rineWorld.getDimKey() : "minecraft:overworld");
        this.server = server;
        this.rineWorld = rineWorld;
        ChunkGenerator gen = new ChunkGenerator(
            dimensionKey(),
            dimensionType().minY(),
            dimensionType().height(),
            dimensionKey().equals("minecraft:the_nether") ? 32 : 63
        );
        this.chunkSource = new ServerChunkCache(this, gen);
    }

    public MinecraftServer getServer() { return server; }
    public String dimensionKey() { return rineWorld.getDimKey(); }

    @Override
    public ServerLevel getLevel() { return this; }

    @Override
    public long getSeed() { return 0L; }

    @Override
    public ServerChunkCache getChunkSource() { return chunkSource; }

    @Override
    public CraftWorld getWorld() {
        CraftWorld cw = craftWorld;
        if (cw == null) {
            cw = new CraftWorld(rineWorld.asBukkit(), this);
            this.craftWorld = cw;
        }
        return cw;
    }

    @Override
    public LevelEntityGetter<Entity> getEntities() {
        return entityManager.getEntityGetter();
    }

    public LevelChunk getChunk(int cx, int cz) {
        long key = ChunkPos.asLong(cx, cz);
        LevelChunk existing = chunkCache.get(key);
        if (existing != null) {
            return existing;
        }
        if (chunkCache.size() >= MAX_CHUNK_CACHE_SIZE) {
            chunkCache.clear();
        }
        return chunkCache.computeIfAbsent(key, k -> new LevelChunk(this, new ChunkPos(cx, cz)));
    }

    public void evictChunk(int cx, int cz) {
        chunkCache.remove(ChunkPos.asLong(cx, cz));
    }

    @Override
    public LevelChunk getChunk(int cx, int cz, ChunkStatus status, boolean load) {
        return getChunk(cx, cz);
    }

    public LevelChunk getChunkAt(BlockPos pos) {
        return getChunk(pos.getX() >> 4, pos.getZ() >> 4);
    }

    @Override
    public BlockState getBlockState(BlockPos pos) {
        return getChunkAt(pos).getBlockState(pos);
    }

    @Override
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

    private boolean registerEntityDirect(Entity entity) {
        if (entity == null) return false;
        entity.valid = true;
        entities.put(entity.getId(), entity);
        return true;
    }

    @Override
    public boolean addFreshEntity(Entity entity) {
        return entityManager.addNewEntity(entity);
    }

    public Entity registerPluginEntity(Entity entity) {
        if (entity != null) {
            entities.put(entity.getId(), entity);
        }
        return entity;
    }

    @Override
    public Entity getEntity(int id) {
        return entities.get(id);
    }

    public void removeEntity(int id) {
        Entity e = entities.remove(id);
        if (e != null) {
            entityManager.removeEntity(e);
            e.discard();
        }
    }

    public void tickEntities() {
        if (entities.isEmpty()) return;
        for (Entity e : new ArrayList<>(entities.values())) {
            if (e.isRemoved()) {
                entities.remove(e.getId());
                entityManager.removeEntity(e);
            } else {
                e.tick();
            }
        }
    }

    public void clearPluginState() {
        chunkCache.clear();
        entities.clear();
        entityManager.clear();
    }

    public List<ServerPlayer> players() {
        List<ServerPlayer> out = new ArrayList<>();
        for (ServerPlayer sp : server.getPlayerList().getPlayers()) {
            if (sp.serverLevel() == this) out.add(sp);
        }
        return out;
    }
}
