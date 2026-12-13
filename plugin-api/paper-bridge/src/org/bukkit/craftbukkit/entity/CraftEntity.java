package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.Entity;

import java.util.UUID;

/**
 * Genuine {@code org.bukkit.craftbukkit.entity.CraftEntity} exposing {@code getHandle()} and
 * {@code setHandle()} for NMS plugins (GSit, Citizens, ProtocolLib, GrimAC).
 */
public class CraftEntity extends CraftEntityBase {
    protected net.minecraft.world.entity.Entity entity;

    public CraftEntity(Entity delegate, net.minecraft.world.entity.Entity entity) {
        super(delegate);
        this.entity = entity;
    }

    public net.minecraft.world.entity.Entity getHandle() {
        return entity;
    }

    public void setHandle(net.minecraft.world.entity.Entity entity) {
        this.entity = entity;
    }

    @Override
    public boolean equals(Object obj) {
        if (this == obj) return true;
        if (!(obj instanceof CraftEntity other)) return false;
        UUID uid = getUniqueId();
        UUID otherUid = other.getUniqueId();
        if (uid != null && otherUid != null) {
            return uid.equals(otherUid);
        }
        return getEntityId() == other.getEntityId();
    }

    @Override
    public int hashCode() {
        UUID uid = getUniqueId();
        return uid != null ? uid.hashCode() : Integer.hashCode(getEntityId());
    }
}
