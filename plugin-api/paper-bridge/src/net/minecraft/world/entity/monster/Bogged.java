package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Bogged extends AbstractSkeleton {
    public Bogged(EntityType<? extends Bogged> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Bogged(Level level) { super((EntityType<? extends AbstractSkeleton>) (EntityType<?>) EntityTypes.byKey("minecraft:bogged"), level); }
}
