package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.Animals;

public class CraftAnimals extends CraftAnimalsBase {
    public CraftAnimals(Animals delegate, net.minecraft.world.entity.Entity entity) {
        super(delegate, entity);
    }

    @Override
    public net.minecraft.world.entity.animal.Animal getHandle() {
        return (net.minecraft.world.entity.animal.Animal) entity;
    }
}
