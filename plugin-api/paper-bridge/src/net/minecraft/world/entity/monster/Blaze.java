package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Blaze extends Monster {
    public Blaze(EntityType<? extends Blaze> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Blaze(Level level) { super((EntityType<? extends Monster>) (EntityType<?>) EntityTypes.byKey("minecraft:blaze"), level); }
}
