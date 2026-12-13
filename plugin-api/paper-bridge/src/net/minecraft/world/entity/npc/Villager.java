package net.minecraft.world.entity.npc;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class Villager extends AbstractVillager {
    public Villager(EntityType<? extends Villager> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Villager(Level level) { super((EntityType<? extends AbstractVillager>) (EntityType<?>) EntityTypes.VILLAGER, level); }
}
