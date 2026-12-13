package org.bukkit.craftbukkit.entity;

import com.mojang.authlib.GameProfile;
import net.minecraft.server.level.ServerPlayer;
import org.bukkit.Bukkit;
import org.bukkit.entity.Player;
import org.bukkit.event.player.PlayerRegisterChannelEvent;
import org.bukkit.event.player.PlayerUnregisterChannelEvent;
import org.bukkit.plugin.messaging.StandardMessenger;
import rine.paper.RinePlayer;
import rine.paper.RineServer;

/**
 * Genuine {@code org.bukkit.craftbukkit.entity.CraftPlayer} extending {@code CraftHumanEntity} and exposing
 * {@code getHandle()} -> {@code ServerPlayer}, {@code getProfile()} -> {@code GameProfile}, and
 * {@code addChannel}/{@code removeChannel} for ProtocolLib, GrimAC, PacketEvents, Citizens, LuckPerms, and Simple Voice Chat.
 */
public class CraftPlayer extends CraftHumanEntity {
    private final ServerPlayer entity;

    public CraftPlayer(Player delegate, ServerPlayer entity) {
        super(delegate, entity);
        this.entity = entity;
    }

    @Override
    public ServerPlayer getHandle() { return entity; }
    public GameProfile getProfile() { return entity.getGameProfile(); }

    public boolean addChannel(String channel) {
        String validated = StandardMessenger.validateAndCorrectChannel(channel);
        RinePlayer rp = RineServer.get().getOnlinePlayerImpl(getName());
        boolean added = rp != null && rp.addListeningChannel(validated);
        if (added) {
            Bukkit.getPluginManager().callEvent(new PlayerRegisterChannelEvent(this, validated));
        }
        return added;
    }

    public boolean removeChannel(String channel) {
        String validated = StandardMessenger.validateAndCorrectChannel(channel);
        RinePlayer rp = RineServer.get().getOnlinePlayerImpl(getName());
        boolean removed = rp != null && rp.removeListeningChannel(validated);
        if (removed) {
            Bukkit.getPluginManager().callEvent(new PlayerUnregisterChannelEvent(this, validated));
        }
        return removed;
    }
}
