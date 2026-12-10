package net.minecraft.server.network;

import net.minecraft.network.Connection;
import net.minecraft.network.protocol.Packet;
import net.minecraft.server.MinecraftServer;

/**
 * Vanilla 26.3 `net.minecraft.server.network.ServerCommonPacketListenerImpl`.
 * Exposes `public final Connection connection;` reflected by ProtocolLib & PacketEvents.
 */
public class ServerCommonPacketListenerImpl {
    public final MinecraftServer server;
    public final Connection connection;

    public ServerCommonPacketListenerImpl(MinecraftServer server, Connection connection) {
        this.server = server;
        this.connection = connection;
    }

    public void send(Packet<?> packet) {
        if (connection != null && packet != null) {
            connection.send(packet);
        }
    }

    public Connection getConnection() {
        return connection;
    }
}
