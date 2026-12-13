package net.minecraft.world.level;

import net.minecraft.core.Registry;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.level.entity.LevelEntityGetter;
import org.bukkit.craftbukkit.CraftWorld;

/** Vanilla 26.3 `net.minecraft.world.level.Level`. */
public abstract class Level {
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

    public DimensionType dimensionType() { return dimensionType; }
    public ResourceKey<Level> dimension() { return dimension; }
    public boolean isClientSide() { return false; }
}
