package net.minecraft.world.entity.animal.horse;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Horse extends AbstractHorse {
    public Horse(EntityType<? extends Horse> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Horse(Level level) { super((EntityType<? extends AbstractHorse>) (EntityType<?>) EntityTypes.byKey("minecraft:horse"), level); }
}
