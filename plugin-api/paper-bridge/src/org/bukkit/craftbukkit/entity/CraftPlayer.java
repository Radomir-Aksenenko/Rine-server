package org.bukkit.craftbukkit.entity;

import com.mojang.authlib.GameProfile;
import net.minecraft.server.level.ServerPlayer;
import org.bukkit.entity.Player;

/**
 * Genuine `org.bukkit.craftbukkit.entity.CraftPlayer` extending `CraftHumanEntity` and exposing
 * `getHandle()` -> `ServerPlayer` and `getProfile()` -> `GameProfile` for ProtocolLib, GrimAC, PacketEvents, Citizens, and LuckPerms.
 */
public class CraftPlayer extends CraftHumanEntity {
    private final ServerPlayer entity;

    public CraftPlayer(Player delegate, ServerPlayer entity) {
        super(delegate);
        this.entity = entity;
    }

    public ServerPlayer getHandle() { return entity; }
    public GameProfile getProfile() { return entity.getGameProfile(); }
}
