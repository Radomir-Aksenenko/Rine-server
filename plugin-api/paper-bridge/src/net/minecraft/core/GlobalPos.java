package net.minecraft.core;

import net.minecraft.resources.ResourceKey;
import net.minecraft.world.level.Level;

/** Vanilla 26.3 `net.minecraft.core.GlobalPos`. */
public record GlobalPos(ResourceKey<Level> dimension, BlockPos pos) {
    public static GlobalPos of(ResourceKey<Level> dimension, BlockPos pos) {
        return new GlobalPos(dimension, pos);
    }

    @Override
    public String toString() {
        return this.dimension + " " + this.pos;
    }
}
