package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Skeleton extends AbstractSkeleton {
    public Skeleton(EntityType<? extends Skeleton> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Skeleton(Level level) { super((EntityType<? extends AbstractSkeleton>) (EntityType<?>) EntityTypes.SKELETON, level); }
}
