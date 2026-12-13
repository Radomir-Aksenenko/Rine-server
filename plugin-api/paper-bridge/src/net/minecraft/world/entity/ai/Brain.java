package net.minecraft.world.entity.ai;

import net.minecraft.world.entity.LivingEntity;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.Brain`. */
public class Brain<E extends LivingEntity> {
    public void tick(net.minecraft.server.level.ServerLevel level, E entity) {}
    public void stopAll(net.minecraft.server.level.ServerLevel level, E entity) {}
}
