package net.minecraft.world.entity;

import net.minecraft.world.level.Level;

/** Vanilla 26.3 `net.minecraft.world.entity.FlyingMob`. */
public class FlyingMob extends Mob {
    public FlyingMob(EntityType<? extends FlyingMob> type, Level level) {
        super(type, level);
    }
}
