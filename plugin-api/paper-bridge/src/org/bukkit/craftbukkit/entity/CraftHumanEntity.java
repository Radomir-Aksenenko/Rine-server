package org.bukkit.craftbukkit.entity;

import net.minecraft.world.entity.Entity;
import org.bukkit.entity.Player;
import org.bukkit.permissions.PermissibleBase;

/**
 * CraftBukkit {@code CraftHumanEntity} exposing {@code protected PermissibleBase perm;}
 * so LuckPerms' {@code PermissibleInjector} can reflectively replace the player's permissible.
 */
public class CraftHumanEntity extends CraftPlayerBase {
    protected PermissibleBase perm;

    public CraftHumanEntity(Player delegate, Entity entity) {
        super(delegate, entity);
        this.perm = new PermissibleBase(this);
    }

    public CraftHumanEntity(Player delegate) {
        this(delegate, null);
    }

    public PermissibleBase getPermissible() {
        return perm;
    }

    @Override
    public net.minecraft.world.entity.player.Player getHandle() {
        return entity instanceof net.minecraft.world.entity.player.Player p ? p : null;
    }
}
