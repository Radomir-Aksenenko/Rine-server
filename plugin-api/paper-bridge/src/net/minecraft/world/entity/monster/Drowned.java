package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Drowned extends Zombie {
    public Drowned(EntityType<? extends Drowned> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Drowned(Level level) { super((EntityType<? extends Zombie>) (EntityType<?>) EntityTypes.byKey("minecraft:drowned"), level); }
}
