package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Vex extends Monster {
    public Vex(EntityType<? extends Vex> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Vex(Level level) { super((EntityType<? extends Monster>) (EntityType<?>) EntityTypes.byKey("minecraft:vex"), level); }
}
