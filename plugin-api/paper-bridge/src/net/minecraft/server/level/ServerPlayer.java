package net.minecraft.server.level;

import com.mojang.authlib.GameProfile;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.world.entity.player.Player;
import rine.paper.RinePlayer;

/**
 * Vanilla 26.3 `net.minecraft.server.level.ServerPlayer`.
 * Exposes `public ServerGamePacketListenerImpl connection;` — the exact field reflected by
 * ProtocolLib, GrimAC, PacketEvents, and Citizens.
 * Supports both real online players (backed by `RinePlayer`) and synthetic NPC players (Citizens).
 */
public class ServerPlayer extends Player {
    public final MinecraftServer server;
    public ServerGamePacketListenerImpl connection;
    private final RinePlayer bukkitBacking;

    /** Real online player constructor. */
    public ServerPlayer(MinecraftServer server, ServerLevel level, GameProfile profile, RinePlayer backing) {
        super(level, profile);
        this.server = server;
        this.bukkitBacking = backing;
        Connection conn = new Connection(PacketFlow.SERVERBOUND, profile.name());
        this.connection = new ServerGamePacketListenerImpl(server, conn, this);
        if (server != null && server.getConnection() != null) {
            server.getConnection().addConnection(conn);
        }
    }

    /** Synthetic NPC player constructor (Citizens pattern: `new ServerPlayer(server, level, profile)`). */
    public ServerPlayer(MinecraftServer server, ServerLevel level, GameProfile profile) {
        super(level, profile);
        this.server = server;
        this.bukkitBacking = null;
        this.connection = null;
    }

    public ServerLevel serverLevel() { return level; }
    public org.bukkit.entity.Player getBukkitEntity() { return bukkitBacking != null ? bukkitBacking.asBukkit() : null; }
    public boolean isSyntheticNpc() { return bukkitBacking == null; }

    public void disconnect() {
        if (connection != null && connection.connection != null) {
            if (server != null && server.getConnection() != null) {
                server.getConnection().removeConnection(connection.connection);
            }
            connection.connection.disconnect();
        }
    }
}
