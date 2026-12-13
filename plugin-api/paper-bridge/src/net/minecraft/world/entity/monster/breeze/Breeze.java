package net.minecraft.world.entity.monster.breeze;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.monster.Monster;
import net.minecraft.world.level.Level;

public class Breeze extends Monster {
    public Breeze(EntityType<? extends Breeze> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Breeze(Level level) { super((EntityType<? extends Monster>) (EntityType<?>) EntityTypes.byKey("minecraft:breeze"), level); }
}
