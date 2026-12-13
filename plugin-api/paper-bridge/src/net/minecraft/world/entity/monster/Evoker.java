package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Evoker extends Monster {
    public Evoker(EntityType<? extends Evoker> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Evoker(Level level) { super((EntityType<? extends Monster>) (EntityType<?>) EntityTypes.byKey("minecraft:evoker"), level); }
}
