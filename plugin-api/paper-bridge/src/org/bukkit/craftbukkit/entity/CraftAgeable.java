package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.Ageable;

public class CraftAgeable extends CraftAgeableBase {
    public CraftAgeable(Ageable delegate, net.minecraft.world.entity.Entity entity) {
        super(delegate, entity);
    }

    @Override
    public net.minecraft.world.entity.AgeableMob getHandle() {
        return (net.minecraft.world.entity.AgeableMob) entity;
    }
}
