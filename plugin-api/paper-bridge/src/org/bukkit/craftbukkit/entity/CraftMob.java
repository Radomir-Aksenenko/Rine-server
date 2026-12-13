package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.Mob;

public class CraftMob extends CraftMobBase {
    public CraftMob(Mob delegate, net.minecraft.world.entity.Entity entity) {
        super(delegate, entity);
    }

    @Override
    public net.minecraft.world.entity.Mob getHandle() {
        return (net.minecraft.world.entity.Mob) entity;
    }
}
