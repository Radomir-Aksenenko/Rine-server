package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.Projectile;

public class CraftProjectile extends CraftProjectileBase {
    public CraftProjectile(Projectile delegate, net.minecraft.world.entity.Entity entity) {
        super(delegate, entity);
    }
}
