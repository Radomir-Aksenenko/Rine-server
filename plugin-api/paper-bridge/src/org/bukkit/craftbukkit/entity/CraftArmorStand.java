package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.ArmorStand;

/** Genuine {@code org.bukkit.craftbukkit.entity.CraftArmorStand}. */
public class CraftArmorStand extends CraftArmorStandBase {
    public CraftArmorStand(ArmorStand delegate, net.minecraft.world.entity.decoration.ArmorStand entity) {
        super(delegate, entity);
    }

    @Override
    public net.minecraft.world.entity.decoration.ArmorStand getHandle() {
        return (net.minecraft.world.entity.decoration.ArmorStand) entity;
    }
}
