package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Witch extends Monster {
    public Witch(EntityType<? extends Witch> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Witch(Level level) { super((EntityType<? extends Monster>) (EntityType<?>) EntityTypes.byKey("minecraft:witch"), level); }
}
