package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.Zombie;

public class CraftZombie extends CraftZombieBase {
    public CraftZombie(Zombie delegate, net.minecraft.world.entity.Entity entity) {
        super(delegate, entity);
    }

    @Override
    public net.minecraft.world.entity.monster.Zombie getHandle() {
        return (net.minecraft.world.entity.monster.Zombie) entity;
    }
}
