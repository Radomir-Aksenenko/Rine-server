package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class WitherSkeleton extends AbstractSkeleton {
    public WitherSkeleton(EntityType<? extends WitherSkeleton> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public WitherSkeleton(Level level) { super((EntityType<? extends AbstractSkeleton>) (EntityType<?>) EntityTypes.byKey("minecraft:wither_skeleton"), level); }
}
