package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Endermite extends Monster {
    public Endermite(EntityType<? extends Endermite> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Endermite(Level level) { super((EntityType<? extends Monster>) (EntityType<?>) EntityTypes.byKey("minecraft:endermite"), level); }
}
