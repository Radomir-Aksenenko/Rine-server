package net.minecraft.world.level;

import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.Registry;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.ChunkSource;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.entity.LevelEntityGetter;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.lighting.LevelLightEngine;
import org.bukkit.craftbukkit.CraftWorld;

/** Vanilla 26.3 `net.minecraft.world.level.Level`. */
public abstract class Level implements LevelAccessor {
    private static final ResourceKey<Registry<Level>> DIMENSION_REGISTRY =
        ResourceKey.createRegistryKey(Identifier.withDefaultNamespace("dimension"));

    private final ResourceKey<Level> dimension;
    private final DimensionType dimensionType;

    protected Level(String dimKey) {
        String key = (dimKey == null || dimKey.isEmpty()) ? "minecraft:overworld" : dimKey;
        this.dimension = ResourceKey.create(DIMENSION_REGISTRY, Identifier.parse(key));
        this.dimensionType = switch (key) {
            case "minecraft:the_nether" -> DimensionType.NETHER;
            case "minecraft:the_end" -> DimensionType.END;
            default -> DimensionType.OVERWORLD;
        };
    }

    public abstract CraftWorld getWorld();
    public abstract LevelEntityGetter<Entity> getEntities();
    public abstract Entity getEntity(int id);
    public abstract ChunkSource getChunkSource();

    public LevelLightEngine getLightEngine() {
        return getChunkSource().getLightEngine();
    }

    public int getBrightness(LightLayer layer, BlockPos pos) {
        return getLightEngine().getLayerListener(layer).getLightValue(pos);
    }

    public int getRawBrightness(BlockPos pos, int skyDampen) {
        return getLightEngine().getRawBrightness(pos, skyDampen);
    }

    @Override
    public int getMinY() {
        return dimensionType.minY();
    }

    @Override
    public int getHeight() {
        return dimensionType.height();
    }

    @Override
    public ChunkAccess getChunk(int cx, int cz, ChunkStatus status, boolean load) {
        return getChunkSource().getChunk(cx, cz, status, load);
    }

    @Override
    public int getHeight(Heightmap.Types type, int x, int z) {
        return getChunk(x >> 4, z >> 4).getHeight(type, x, z);
    }

    @Override
    public Holder<Biome> getNoiseBiome(int quartX, int quartY, int quartZ) {
        return getChunk(quartX >> 2, quartZ >> 2).getNoiseBiome(quartX, quartY, quartZ);
    }

    @Override
    public boolean setBlock(BlockPos pos, BlockState state, int flags) {
        return false;
    }

    @Override
    public boolean addFreshEntity(Entity entity) {
        return false;
    }

    public DimensionType dimensionType() { return dimensionType; }
    public ResourceKey<Level> dimension() { return dimension; }
    public boolean isClientSide() { return false; }
}
