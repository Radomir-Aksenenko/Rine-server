package net.minecraft.world.entity.animal;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Fox extends Animal {
    public Fox(EntityType<? extends Fox> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Fox(Level level) { super((EntityType<? extends Animal>) (EntityType<?>) EntityTypes.byKey("minecraft:fox"), level); }
}
