package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.Monster;

public class CraftMonster extends CraftMonsterBase {
    public CraftMonster(Monster delegate, net.minecraft.world.entity.Entity entity) {
        super(delegate, entity);
    }

    @Override
    public net.minecraft.world.entity.monster.Monster getHandle() {
        return (net.minecraft.world.entity.monster.Monster) entity;
    }
}
