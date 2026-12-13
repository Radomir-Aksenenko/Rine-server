package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Husk extends Zombie {
    public Husk(EntityType<? extends Husk> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Husk(Level level) { super((EntityType<? extends Zombie>) (EntityType<?>) EntityTypes.byKey("minecraft:husk"), level); }
}
