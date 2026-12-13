package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.AreaEffectCloud;

/** Genuine {@code org.bukkit.craftbukkit.entity.CraftAreaEffectCloud}. */
public class CraftAreaEffectCloud extends CraftAreaEffectCloudBase {
    public CraftAreaEffectCloud(AreaEffectCloud delegate, net.minecraft.world.entity.AreaEffectCloud entity) {
        super(delegate, entity);
    }

    @Override
    public net.minecraft.world.entity.AreaEffectCloud getHandle() {
        return (net.minecraft.world.entity.AreaEffectCloud) entity;
    }
}
