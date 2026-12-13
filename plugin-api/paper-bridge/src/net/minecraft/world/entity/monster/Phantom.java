package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.FlyingMob;
import net.minecraft.world.level.Level;

public class Phantom extends FlyingMob {
    public Phantom(EntityType<? extends Phantom> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Phantom(Level level) { super((EntityType<? extends FlyingMob>) (EntityType<?>) EntityTypes.byKey("minecraft:phantom"), level); }
}
