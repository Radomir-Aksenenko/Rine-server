package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Guardian extends Monster {
    public Guardian(EntityType<? extends Guardian> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Guardian(Level level) { super((EntityType<? extends Monster>) (EntityType<?>) EntityTypes.byKey("minecraft:guardian"), level); }
}
