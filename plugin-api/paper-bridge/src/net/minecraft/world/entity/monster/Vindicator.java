package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Vindicator extends Monster {
    public Vindicator(EntityType<? extends Vindicator> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Vindicator(Level level) { super((EntityType<? extends Monster>) (EntityType<?>) EntityTypes.byKey("minecraft:vindicator"), level); }
}
