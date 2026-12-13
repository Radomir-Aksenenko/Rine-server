package net.minecraft.world.entity.ambient;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Bat extends AmbientCreature {
    public Bat(EntityType<? extends Bat> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Bat(Level level) { super((EntityType<? extends AmbientCreature>) (EntityType<?>) EntityTypes.byKey("minecraft:bat"), level); }
}
