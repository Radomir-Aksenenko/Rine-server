package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class MagmaCube extends Slime {
    public MagmaCube(EntityType<? extends MagmaCube> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public MagmaCube(Level level) { super((EntityType<? extends Slime>) (EntityType<?>) EntityTypes.byKey("minecraft:magma_cube"), level); }
}
