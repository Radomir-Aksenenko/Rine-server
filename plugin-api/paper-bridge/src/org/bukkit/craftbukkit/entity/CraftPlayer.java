package org.bukkit.craftbukkit.entity;

import com.mojang.authlib.GameProfile;
import net.minecraft.server.level.ServerPlayer;
import org.bukkit.entity.Player;

/**
 * Genuine `org.bukkit.craftbukkit.entity.CraftPlayer` exposing `getHandle()` -> `ServerPlayer`
 * and `getProfile()` -> `GameProfile` for ProtocolLib, GrimAC, PacketEvents, and Citizens.
 */
public class CraftPlayer extends CraftPlayerBase {
    private final ServerPlayer entity;

    public CraftPlayer(Player delegate, ServerPlayer entity) {
        super(delegate);
        this.entity = entity;
    }

    public ServerPlayer getHandle() { return entity; }
    public GameProfile getProfile() { return entity.getGameProfile(); }
}
