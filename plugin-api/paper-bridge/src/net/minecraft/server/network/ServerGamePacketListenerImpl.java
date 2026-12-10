package net.minecraft.server.network;

import net.minecraft.network.Connection;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerPlayer;

/**
 * Vanilla 26.3 `net.minecraft.server.network.ServerGamePacketListenerImpl`.
 * Exposes `public ServerPlayer player;` and inherits `public final Connection connection;`.
 */
public class ServerGamePacketListenerImpl extends ServerCommonPacketListenerImpl {
    public ServerPlayer player;

    public ServerGamePacketListenerImpl(MinecraftServer server, Connection connection, ServerPlayer player) {
        super(server, connection);
        this.player = player;
    }

    public ServerPlayer getPlayer() { return player; }

    public void teleport(double x, double y, double z, float yaw, float pitch) {
        if (player != null) {
            player.setPos(x, y, z);
            player.setYRot(yaw);
            player.setXRot(pitch);
        }
    }
}
