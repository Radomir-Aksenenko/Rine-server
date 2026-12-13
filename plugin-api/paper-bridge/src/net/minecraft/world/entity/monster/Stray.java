package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Stray extends AbstractSkeleton {
    public Stray(EntityType<? extends Stray> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Stray(Level level) { super((EntityType<? extends AbstractSkeleton>) (EntityType<?>) EntityTypes.byKey("minecraft:stray"), level); }
}
