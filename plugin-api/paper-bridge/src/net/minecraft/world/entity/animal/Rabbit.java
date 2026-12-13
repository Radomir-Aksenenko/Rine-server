package net.minecraft.world.entity.animal;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Rabbit extends Animal {
    public Rabbit(EntityType<? extends Rabbit> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Rabbit(Level level) { super((EntityType<? extends Animal>) (EntityType<?>) EntityTypes.byKey("minecraft:rabbit"), level); }
}
