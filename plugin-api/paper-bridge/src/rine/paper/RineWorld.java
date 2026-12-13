package rine.paper;

import com.google.gson.JsonObject;
import net.minecraft.core.BlockPos;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.level.block.state.BlockState;
import org.bukkit.Chunk;
import org.bukkit.ChunkSnapshot;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.World;
import org.bukkit.block.Biome;
import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.block.Chest;
import org.bukkit.block.Container;
import org.bukkit.block.Sign;
import org.bukkit.block.TileState;
import org.bukkit.block.data.BlockData;
import org.bukkit.craftbukkit.CraftChunk;
import org.bukkit.craftbukkit.CraftWorld;
import org.bukkit.craftbukkit.block.CraftBlock;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.util.BoundingBox;
import org.bukkit.util.VoxelShape;

import java.nio.charset.StandardCharsets;
import java.util.Collection;
import java.util.Collections;
import java.util.List;
import java.util.UUID;

/** Live Bukkit World + Block backed by Rine's NativeBridge. */
public final class RineWorld {
    private final String name;
    private final String dimKey;
    private final UUID uid;
    private final World bukkitWorld;
    private final ServerLevel nmsLevel;
    private long time = 1000L;
    private boolean storm = false;
    private boolean thundering = false;
    private final java.util.concurrent.ConcurrentHashMap<Long, RinePersistentDataContainer> blockPdcs =
        new java.util.concurrent.ConcurrentHashMap<>();

    private static long packPos(int x, int y, int z) {
        return (((long) (x & 0x3FFFFFF)) << 38) | (((long) (z & 0x3FFFFFF)) << 12) | ((long) (y & 0xFFF));
    }

    RinePersistentDataContainer pdcForBlock(int x, int y, int z) {
        return blockPdcs.computeIfAbsent(packPos(x, y, z), k -> new RinePersistentDataContainer());
    }

    public RineWorld(String name, String dimKey) {
        this.name = name;
        this.dimKey = dimKey;
        this.uid = UUID.nameUUIDFromBytes(("rine:world:" + dimKey).getBytes(StandardCharsets.UTF_8));
        this.nmsLevel = new ServerLevel(MinecraftServer.getServer(), this);
        World proxy = Proxies.implement(World.class, this);
        this.bukkitWorld = new CraftWorld(proxy, nmsLevel);
    }

    public World asBukkit() { return bukkitWorld; }
    public ServerLevel nmsLevel() { return nmsLevel; }
    public String getName() { return name; }
    public String getDimKey() { return dimKey; }
    public UUID getUID() { return uid; }
    public long getTime() { return time; }
    public long getFullTime() { return time; }

    public int getMinHeight() {
        return "minecraft:overworld".equals(dimKey) ? -64 : 0;
    }

    public int getMaxHeight() {
        return "minecraft:overworld".equals(dimKey) ? 320 : 256;
    }

    public int getSimulationDistance() { return 8; }
    public int getViewDistance() { return 10; }
    public int getSendViewDistance() { return 10; }

    public int getLogicalHeight() {
        return "minecraft:the_nether".equals(dimKey) ? 128 : getMaxHeight();
    }

    public World.Environment getEnvironment() {
        if ("minecraft:the_nether".equals(dimKey)) return World.Environment.NETHER;
        if ("minecraft:the_end".equals(dimKey)) return World.Environment.THE_END;
        return World.Environment.NORMAL;
    }

    public Biome getBiome(int x, int y, int z) {
        JsonObject res = RineJson.parseObject(
            NativeBridge.querySync(RineJson.query("biome_at", "dim", dimKey, "x", x, "y", y, "z", z))
        );
        if (res.has("name")) {
            String raw = res.get("name").getAsString();
            NamespacedKey key = NamespacedKey.fromString(raw);
            if (key != null) {
                Biome b = Registry.BIOME.get(key);
                if (b != null) return b;
            }
        }
        if ("minecraft:the_nether".equals(dimKey)) return Biome.NETHER_WASTES;
        if ("minecraft:the_end".equals(dimKey)) return Biome.THE_END;
        return Biome.PLAINS;
    }

    public Biome getBiome(Location loc) {
        return loc == null ? Biome.PLAINS : getBiome(loc.getBlockX(), loc.getBlockY(), loc.getBlockZ());
    }

    public void setTime(long time) {
        this.time = time;
        NativeBridge.pushAction(RineJson.action("set_world_time", "dim", dimKey, "time", time));
    }

    public boolean hasStorm() { return storm; }
    public void setStorm(boolean storm) {
        this.storm = storm;
        NativeBridge.pushAction(RineJson.action("set_world_weather", "dim", dimKey, "raining", storm, "thundering", thundering, "duration_ticks", 6000));
    }

    public boolean isThundering() { return thundering; }
    public void setThundering(boolean thundering) {
        this.thundering = thundering;
        NativeBridge.pushAction(RineJson.action("set_world_weather", "dim", dimKey, "raining", storm, "thundering", thundering, "duration_ticks", 6000));
    }

    public Block getBlockAt(int x, int y, int z) {
        return createBlock(x, y, z, null);
    }

    public Block getBlockAt(Location loc) {
        return createBlock(loc.getBlockX(), loc.getBlockY(), loc.getBlockZ(), null);
    }

    public Block createBlock(int x, int y, int z, String knownState) {
        Block proxy = Proxies.implement(Block.class, new BlockDelegate(this, x, y, z, knownState));
        BlockState nms = knownState != null ? BlockState.ofSpec(knownState) : BlockState.AIR;
        return new CraftBlock(proxy, new BlockPos(x, y, z), nms);
    }

    public Chunk getChunkAt(int x, int z) {
        Chunk proxy = Proxies.implement(Chunk.class, new Object() {
            public World getWorld() { return bukkitWorld; }
            public int getX() { return x; }
            public int getZ() { return z; }
            public boolean isLoaded() {
                JsonObject res = RineJson.parseObject(
                    NativeBridge.querySync(RineJson.query("chunk_loaded", "dim", dimKey, "cx", x, "cz", z))
                );
                return res.has("value") && res.get("value").getAsBoolean();
            }
            public ChunkSnapshot getChunkSnapshot() {
                return getChunkSnapshot(true, false, false);
            }
            public ChunkSnapshot getChunkSnapshot(boolean includeMaxblocky, boolean includeBiome, boolean includeBiomeTempRain) {
                return createChunkSnapshot(x, z);
            }
        });
        return new CraftChunk(proxy, nmsLevel.getChunk(x, z));
    }

    private ChunkSnapshot createChunkSnapshot(int cx, int cz) {
        int minSec = getMinHeight() >> 4;
        int maxSec = getMaxHeight() >> 4;
        short[][] sections = new short[maxSec - minSec][];
        for (int sy = minSec; sy < maxSec; sy++) {
            sections[sy - minSec] = NativeBridge.getSectionBlocks(dimKey, cx, sy, cz);
        }
        return Proxies.implement(ChunkSnapshot.class, new Object() {
            public int getX() { return cx; }
            public int getZ() { return cz; }
            public String getWorldName() { return name; }
            public boolean isSectionEmpty(int sy) {
                int idx = sy;
                if (idx < 0 || idx >= sections.length) return true;
                short[] arr = sections[idx];
                if (arr == null) return true;
                for (short s : arr) if (s != 0) return false;
                return true;
            }
            public BlockData getBlockData(int lx, int y, int lz) {
                int sy = (y >> 4) - minSec;
                if (sy < 0 || sy >= sections.length || sections[sy] == null) return RineBlockData.of(Material.AIR);
                int id = sections[sy][((y & 15) << 8) | ((lz & 15) << 4) | (lx & 15)] & 0xFFFF;
                return RineBlockData.ofSpec(NativeBridge.blockStateName(id));
            }
            public Material getBlockType(int lx, int y, int lz) {
                return getBlockData(lx, y, lz).getMaterial();
            }
            public int getHighestBlockYAt(int lx, int lz) {
                for (int y = getMaxHeight() - 1; y >= getMinHeight(); y--) {
                    if (getBlockType(lx, y, lz) != Material.AIR) return y;
                }
                return getMinHeight();
            }
            public Biome getBiome(int lx, int y, int lz) {
                return RineWorld.this.getBiome((cx << 4) + lx, y, (cz << 4) + lz);
            }
        });
    }

    public Entity spawnEntity(Location loc, EntityType type) {
        int eid = NativeBridge.allocEntityId();
        String et = "minecraft:" + type.name().toLowerCase();
        NativeBridge.pushAction(RineJson.action("spawn_entity",
            "entity_id", eid, "entity_type", et, "dim", dimKey, "x", loc.getX(), "y", loc.getY(), "z", loc.getZ()));
        return RineEntity.create(this, eid, et, loc.getX(), loc.getY(), loc.getZ());
    }

    @SuppressWarnings("unchecked")
    public <T extends Entity> T spawn(Location loc, Class<T> clazz) {
        return spawn(loc, clazz, null);
    }

    @SuppressWarnings("unchecked")
    public <T extends Entity> T spawn(Location loc, Class<T> clazz, java.util.function.Consumer<? super T> function) {
        EntityType et = EntityType.ARMOR_STAND;
        if (clazz != null) {
            for (EntityType candidate : EntityType.values()) {
                if (candidate.getEntityClass() != null && clazz.isAssignableFrom(candidate.getEntityClass())) {
                    et = candidate;
                    break;
                }
            }
        }
        Entity spawned = spawnEntity(loc, et);
        T typed = (clazz != null && clazz.isInstance(spawned))
            ? clazz.cast(spawned)
            : (clazz != null ? Proxies.implement(clazz, spawned) : (T) spawned);
        if (function != null) function.accept(typed);
        return typed;
    }

    public java.util.List<org.bukkit.entity.Player> getPlayers() {
        java.util.List<org.bukkit.entity.Player> out = new java.util.ArrayList<>();
        for (org.bukkit.entity.Player p : RineServer.get().getOnlinePlayers()) {
            if (p.getWorld() == bukkitWorld) out.add(p);
        }
        return out;
    }

    public java.util.Collection<Entity> getNearbyEntities(Location loc, double dx, double dy, double dz) {
        double r = Math.max(dx, Math.max(dy, dz));
        JsonObject res = RineJson.parseObject(NativeBridge.querySync(
            RineJson.query("entities_in_radius", "dim", dimKey, "x", loc.getX(), "y", loc.getY(), "z", loc.getZ(), "radius", r)));
        java.util.List<Entity> out = new java.util.ArrayList<>();
        if (res.has("entities") && res.get("entities").isJsonArray()) {
            for (com.google.gson.JsonElement el : res.getAsJsonArray("entities")) {
                if (!el.isJsonObject()) continue;
                JsonObject eo = el.getAsJsonObject();
                int eid = eo.has("entity_id") ? eo.get("entity_id").getAsInt() : 0;
                String et = eo.has("entity_type") ? eo.get("entity_type").getAsString() : "minecraft:pig";
                com.google.gson.JsonArray pos = eo.getAsJsonArray("pos");
                double ex = pos != null && pos.size() >= 3 ? pos.get(0).getAsDouble() : loc.getX();
                double ey = pos != null && pos.size() >= 3 ? pos.get(1).getAsDouble() : loc.getY();
                double ez = pos != null && pos.size() >= 3 ? pos.get(2).getAsDouble() : loc.getZ();
                out.add(RineEntity.create(this, eid, et, ex, ey, ez));
            }
        }
        return out;
    }

    public void playSound(Location loc, org.bukkit.Sound sound, float volume, float pitch) {
        if (loc == null || sound == null) return;
        playSound(loc, sound.getKey().toString(), volume, pitch);
    }

    public void playSound(Location loc, String sound, float volume, float pitch) {
        if (loc == null || sound == null) return;
        NativeBridge.pushAction(RineJson.action("play_sound",
            "dim", dimKey, "sound", sound, "x", loc.getX(), "y", loc.getY(), "z", loc.getZ(), "volume", volume, "pitch", pitch));
    }

    public void spawnParticle(org.bukkit.Particle particle, Location loc, int count, double dx, double dy, double dz, double speed) {
        if (particle == null || loc == null) return;
        NativeBridge.pushAction(RineJson.action("spawn_particle",
            "dim", dimKey, "particle", "minecraft:" + particle.name().toLowerCase(),
            "x", loc.getX(), "y", loc.getY(), "z", loc.getZ(),
            "count", count, "dx", (float) dx, "dy", (float) dy, "dz", (float) dz, "speed", (float) speed));
    }

    public org.bukkit.Difficulty getDifficulty() { return org.bukkit.Difficulty.NORMAL; }

    public static Material materialFromState(String state) {
        if (state == null || state.isEmpty()) return Material.AIR;
        String base = state;
        int br = base.indexOf('[');
        if (br >= 0) base = base.substring(0, br);
        if (base.startsWith("minecraft:")) base = base.substring("minecraft:".length());
        Material m = Material.matchMaterial(base);
        return m != null ? m : Material.AIR;
    }

    public static final class BlockDelegate {
        private final RineWorld world;
        private final int x, y, z;
        private String cachedState;

        BlockDelegate(RineWorld world, int x, int y, int z, String knownState) {
            this.world = world;
            this.x = x;
            this.y = y;
            this.z = z;
            this.cachedState = knownState;
        }

        public World getWorld() { return world.asBukkit(); }
        public int getX() { return x; }
        public int getY() { return y; }
        public int getZ() { return z; }
        public Location getLocation() { return new Location(world.asBukkit(), x, y, z); }

        public Material getType() {
            if (cachedState == null) {
                JsonObject res = RineJson.parseObject(
                    NativeBridge.querySync(RineJson.query("block_at", "dim", world.dimKey, "x", x, "y", y, "z", z))
                );
                if (res.has("state")) {
                    cachedState = res.get("state").getAsString();
                } else {
                    cachedState = "minecraft:air";
                }
            }
            return materialFromState(cachedState);
        }

        public void setType(Material type) {
            setType(type, true);
        }

        public void setType(Material type, boolean applyPhysics) {
            String blockId = "minecraft:" + type.name().toLowerCase();
            this.cachedState = blockId;
            NativeBridge.pushAction(RineJson.action("set_block_in",
                "dim", world.dimKey, "x", x, "y", y, "z", z, "block", blockId));
        }

        public boolean isEmpty() { return getType().isAir(); }

        public boolean isLiquid() {
            Material t = getType();
            return t == Material.WATER || t == Material.LAVA;
        }

        public boolean isSolid() {
            return getType().isSolid();
        }

        public boolean isPassable() {
            Material t = getType();
            return t.isAir() || t == Material.WATER || t == Material.LAVA || !t.isCollidable();
        }

        public Block getRelative(int modX, int modY, int modZ) {
            return world.getBlockAt(x + modX, y + modY, z + modZ);
        }

        public Block getRelative(BlockFace face) {
            return face == null
                ? world.getBlockAt(x, y, z)
                : getRelative(face.getModX(), face.getModY(), face.getModZ());
        }

        public Block getRelative(BlockFace face, int distance) {
            return face == null
                ? world.getBlockAt(x, y, z)
                : getRelative(face.getModX() * distance, face.getModY() * distance, face.getModZ() * distance);
        }

        public BoundingBox getBoundingBox() {
            if (isPassable()) {
                return new BoundingBox(x, y, z, x, y, z);
            }
            if (cachedState != null && cachedState.contains("type=bottom")) {
                return new BoundingBox(x, y, z, x + 1.0, y + 0.5, z + 1.0);
            }
            if (cachedState != null && cachedState.contains("type=top")) {
                return new BoundingBox(x, y + 0.5, z, x + 1.0, y + 1.0, z + 1.0);
            }
            return new BoundingBox(x, y, z, x + 1.0, y + 1.0, z + 1.0);
        }

        public VoxelShape getCollisionShape() {
            final List<BoundingBox> boxes;
            if (isPassable()) {
                boxes = Collections.emptyList();
            } else if (cachedState != null && cachedState.contains("type=bottom")) {
                boxes = List.of(new BoundingBox(0.0, 0.0, 0.0, 1.0, 0.5, 1.0));
            } else if (cachedState != null && cachedState.contains("type=top")) {
                boxes = List.of(new BoundingBox(0.0, 0.5, 0.0, 1.0, 1.0, 1.0));
            } else {
                boxes = List.of(new BoundingBox(0.0, 0.0, 0.0, 1.0, 1.0, 1.0));
            }
            return Proxies.implement(VoxelShape.class, new Object() {
                public Collection<BoundingBox> getBoundingBoxes() {
                    return boxes;
                }

                public boolean overlaps(BoundingBox other) {
                    if (other == null) return false;
                    for (BoundingBox b : boxes) {
                        if (b.overlaps(other)) return true;
                    }
                    return false;
                }
            });
        }

        public BlockData getBlockData() {
            getType();
            return RineBlockData.ofSpec(cachedState);
        }

        public void setBlockData(BlockData data) { setBlockData(data, true); }

        public void setBlockData(BlockData data, boolean applyPhysics) {
            if (data == null) return;
            this.cachedState = data.getAsString();
            NativeBridge.pushAction(RineJson.action("set_block_in",
                "dim", world.dimKey, "x", x, "y", y, "z", z, "block", cachedState));
        }

        public org.bukkit.block.BlockState getState() {
            BlockData snapData = getBlockData();
            RinePersistentDataContainer pdc = world.pdcForBlock(x, y, z);
            Material mat = snapData.getMaterial();
            String mn = mat != null ? mat.name() : "";
            Class<? extends org.bukkit.block.BlockState> iface = TileState.class;
            if (mn.equals("CHEST") || mn.equals("TRAPPED_CHEST")) {
                iface = Chest.class;
            } else if (mn.endsWith("_SIGN")) {
                iface = Sign.class;
            } else if (mn.equals("BARREL") || mn.equals("HOPPER") || mn.equals("DISPENSER")
                || mn.equals("DROPPER") || mn.equals("FURNACE") || mn.equals("BLAST_FURNACE")
                || mn.equals("SMOKER") || mn.endsWith("SHULKER_BOX")) {
                iface = Container.class;
            }
            return Proxies.implement(iface, new Object() {
                private BlockData stateData = snapData;
                public World getWorld() { return world.asBukkit(); }
                public int getX() { return x; }
                public int getY() { return y; }
                public int getZ() { return z; }
                public Location getLocation() { return new Location(world.asBukkit(), x, y, z); }
                public Material getType() { return stateData.getMaterial(); }
                public void setType(Material m) { if (m != null) stateData = RineBlockData.of(m); }
                public BlockData getBlockData() { return stateData; }
                public void setBlockData(BlockData d) { if (d != null) stateData = d; }
                public PersistentDataContainer getPersistentDataContainer() { return pdc.asBukkit(); }
                public boolean update() { return update(false, true); }
                public boolean update(boolean force) { return update(force, true); }
                public boolean update(boolean force, boolean applyPhysics) {
                    BlockDelegate.this.setBlockData(stateData, applyPhysics);
                    return true;
                }
            });
        }
    }
}
