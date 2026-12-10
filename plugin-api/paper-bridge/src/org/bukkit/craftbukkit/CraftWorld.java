package org.bukkit.craftbukkit;

import net.minecraft.server.level.ServerLevel;
import org.bukkit.World;

/** Genuine `org.bukkit.craftbukkit.CraftWorld` exposing `getHandle()` -> `ServerLevel` for FAWE & Citizens. */
public class CraftWorld extends CraftWorldBase {
    private final ServerLevel world;

    public CraftWorld(World delegate, ServerLevel world) {
        super(delegate);
        this.world = world;
    }

    public ServerLevel getHandle() { return world; }
}
