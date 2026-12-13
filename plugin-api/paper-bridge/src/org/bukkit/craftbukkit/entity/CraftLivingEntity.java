package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.LivingEntity;

/** Genuine {@code org.bukkit.craftbukkit.entity.CraftLivingEntity}. */
public class CraftLivingEntity extends CraftLivingEntityBase {
    public CraftLivingEntity(LivingEntity delegate, net.minecraft.world.entity.Entity entity) {
        super(delegate, entity);
    }

    @Override
    public net.minecraft.world.entity.LivingEntity getHandle() {
        return (net.minecraft.world.entity.LivingEntity) entity;
    }
}
