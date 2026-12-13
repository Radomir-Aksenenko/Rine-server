package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.Skeleton;

public class CraftSkeleton extends CraftSkeletonBase {
    public CraftSkeleton(Skeleton delegate, net.minecraft.world.entity.Entity entity) {
        super(delegate, entity);
    }

    @Override
    public net.minecraft.world.entity.monster.AbstractSkeleton getHandle() {
        return (net.minecraft.world.entity.monster.AbstractSkeleton) entity;
    }
}
