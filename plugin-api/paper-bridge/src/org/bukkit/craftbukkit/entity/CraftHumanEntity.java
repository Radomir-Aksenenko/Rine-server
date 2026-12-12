package org.bukkit.craftbukkit.entity;

import org.bukkit.entity.Player;
import org.bukkit.permissions.PermissibleBase;

/**
 * CraftBukkit `CraftHumanEntity` exposing `protected PermissibleBase perm;`
 * so LuckPerms' `PermissibleInjector` can reflectively replace the player's permissible.
 */
public class CraftHumanEntity extends CraftPlayerBase {
    protected PermissibleBase perm;

    public CraftHumanEntity(Player delegate) {
        super(delegate);
        this.perm = new PermissibleBase(this);
    }

    public PermissibleBase getPermissible() {
        return perm;
    }
}
