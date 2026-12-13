package net.minecraft.world.entity.monster.piglin;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.monster.Monster;
import net.minecraft.world.level.Level;

public class Piglin extends Monster {
    public Piglin(EntityType<? extends Piglin> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Piglin(Level level) { super((EntityType<? extends Monster>) (EntityType<?>) EntityTypes.byKey("minecraft:piglin"), level); }
}
