package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.Villager;

public class CraftVillager extends CraftVillagerBase {
    public CraftVillager(Villager delegate, net.minecraft.world.entity.Entity entity) {
        super(delegate, entity);
    }

    @Override
    public net.minecraft.world.entity.npc.Villager getHandle() {
        return (net.minecraft.world.entity.npc.Villager) entity;
    }
}
