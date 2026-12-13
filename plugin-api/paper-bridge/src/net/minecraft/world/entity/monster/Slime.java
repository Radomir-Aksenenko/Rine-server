package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.level.Level;

public class Slime extends Mob {
    public Slime(EntityType<? extends Slime> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Slime(Level level) { super((EntityType<? extends Mob>) (EntityType<?>) EntityTypes.byKey("minecraft:slime"), level); }
}
