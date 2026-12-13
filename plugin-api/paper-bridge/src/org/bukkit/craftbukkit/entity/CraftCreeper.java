package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.Creeper;

public class CraftCreeper extends CraftCreeperBase {
    public CraftCreeper(Creeper delegate, net.minecraft.world.entity.Entity entity) {
        super(delegate, entity);
    }

    @Override
    public net.minecraft.world.entity.monster.Creeper getHandle() {
        return (net.minecraft.world.entity.monster.Creeper) entity;
    }
}
