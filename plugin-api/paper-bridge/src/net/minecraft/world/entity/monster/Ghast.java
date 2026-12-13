package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.FlyingMob;
import net.minecraft.world.level.Level;

public class Ghast extends FlyingMob {
    public Ghast(EntityType<? extends Ghast> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Ghast(Level level) { super((EntityType<? extends FlyingMob>) (EntityType<?>) EntityTypes.byKey("minecraft:ghast"), level); }
}
