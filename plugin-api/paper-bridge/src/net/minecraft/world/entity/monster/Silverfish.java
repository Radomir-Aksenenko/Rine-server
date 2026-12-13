package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Silverfish extends Monster {
    public Silverfish(EntityType<? extends Silverfish> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Silverfish(Level level) { super((EntityType<? extends Monster>) (EntityType<?>) EntityTypes.byKey("minecraft:silverfish"), level); }
}
