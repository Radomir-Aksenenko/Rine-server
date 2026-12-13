package net.minecraft.world.entity.npc;

import net.minecraft.world.entity.AgeableMob;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.level.Level;

public abstract class AbstractVillager extends AgeableMob {
    public AbstractVillager(EntityType<? extends AbstractVillager> type, Level level) {
        super(type, level);
    }
}
