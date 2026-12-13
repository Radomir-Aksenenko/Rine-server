package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.PathfinderMob;
import net.minecraft.world.level.Level;

/** Vanilla 26.3 `net.minecraft.world.entity.monster.Monster`. */
public class Monster extends PathfinderMob {
    public Monster(EntityType<? extends Monster> type, Level level) {
        super(type, level);
    }
}
