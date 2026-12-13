package net.minecraft.world.level.entity;

import net.minecraft.core.BlockPos;
import net.minecraft.world.phys.AABB;

import java.util.UUID;

/** Vanilla 26.3 `net.minecraft.world.level.entity.EntityAccess`. */
public interface EntityAccess {
    int getId();
    UUID getUUID();
    BlockPos blockPosition();
    AABB getBoundingBox();
    boolean isRemoved();
}
