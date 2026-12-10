package net.minecraft.server.network;

import io.netty.channel.ChannelFuture;
import net.minecraft.network.Connection;

import java.util.Collections;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;

/**
 * Vanilla 26.3 `net.minecraft.server.network.ServerConnectionListener`.
 * Exposes `channels` and `connections` lists inspected by ProtocolLib & PacketEvents.
 */
public class ServerConnectionListener {
    private final List<ChannelFuture> channels = new CopyOnWriteArrayList<>();
    private final List<Connection> connections = new CopyOnWriteArrayList<>();

    public void addConnection(Connection conn) {
        if (conn != null) connections.add(conn);
    }

    public void removeConnection(Connection conn) {
        if (conn != null) connections.remove(conn);
    }

    public List<Connection> getConnections() {
        return Collections.unmodifiableList(connections);
    }

    public List<ChannelFuture> getChannels() {
        return Collections.unmodifiableList(channels);
    }
}
