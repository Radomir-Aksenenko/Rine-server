package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class ElderGuardian extends Guardian {
    public ElderGuardian(EntityType<? extends ElderGuardian> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public ElderGuardian(Level level) { super((EntityType<? extends Guardian>) (EntityType<?>) EntityTypes.byKey("minecraft:elder_guardian"), level); }
}
