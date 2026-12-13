package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.Creature;

public class CraftCreature extends CraftCreatureBase {
    public CraftCreature(Creature delegate, net.minecraft.world.entity.Entity entity) {
        super(delegate, entity);
    }

    @Override
    public net.minecraft.world.entity.PathfinderMob getHandle() {
        return (net.minecraft.world.entity.PathfinderMob) entity;
    }
}
