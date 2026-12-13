package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.Shulker;

/** Genuine {@code org.bukkit.craftbukkit.entity.CraftShulker}. */
public class CraftShulker extends CraftShulkerBase {
    public CraftShulker(Shulker delegate, net.minecraft.world.entity.monster.Shulker entity) {
        super(delegate, entity);
    }

    @Override
    public net.minecraft.world.entity.monster.Shulker getHandle() {
        return (net.minecraft.world.entity.monster.Shulker) entity;
    }
}
