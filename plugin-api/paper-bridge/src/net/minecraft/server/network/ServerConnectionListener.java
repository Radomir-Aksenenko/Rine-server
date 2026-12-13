package net.minecraft.server.network;

import io.netty.channel.ChannelFuture;
import io.netty.channel.embedded.EmbeddedChannel;
import net.minecraft.network.Connection;

import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.CopyOnWriteArrayList;

/**
 * Vanilla 26.3 `net.minecraft.server.network.ServerConnectionListener`.
 * Exposes `channels` (containing `acceptorChannel.newSucceededFuture()`) and `connections`
 * inspected by ProtocolLib & PacketEvents `SpigotChannelInjector`.
 */
public class ServerConnectionListener {
    private final EmbeddedChannel acceptorChannel = new EmbeddedChannel();
    private List<ChannelFuture> channels = new CopyOnWriteArrayList<>();
    private List<Connection> connections = new CopyOnWriteArrayList<>();

    public ServerConnectionListener() {
        channels.add(acceptorChannel.newSucceededFuture());
    }

    public void acceptConnection(Connection conn, UUID uuid, String name, int protocolVersion) {
        if (conn == null) return;
        connections.add(conn);
        rine.paper.nms.RineNettyChannel ch = conn.rineChannel();
        if (ch == null) return;
        try {
            acceptorChannel.pipeline().fireChannelRead(ch);
            acceptorChannel.runPendingTasks();
            ch.pipeline().fireChannelRegistered();
            ch.pipeline().fireChannelActive();
            ch.runPendingTasks();
        } catch (Throwable t) {
            rine.api.Log.error("ServerConnectionListener acceptConnection failed for " + name, t);
        } finally {
            acceptorChannel.releaseInbound();
            acceptorChannel.releaseOutbound();
        }
        rine.paper.nms.RineNettyChannel.recomputeGlobalInterceptMask();
        ch.replaySyntheticHandshakeToPlay(protocolVersion, uuid, name);
        rine.paper.nms.RineNettyChannel.recomputeGlobalInterceptMask();
    }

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

    @SuppressWarnings("unchecked")
    public void clearPluginHandlers() {
        if (channels != null && "InjectedList".equals(channels.getClass().getSimpleName())) {
            try {
                Method originalList = channels.getClass().getMethod("originalList");
                originalList.setAccessible(true);
                Object orig = originalList.invoke(channels);
                if (orig instanceof List<?> list) {
                    this.channels = (List<ChannelFuture>) list;
                }
            } catch (Throwable ignored) {}
        }
        for (String key : new ArrayList<>(acceptorChannel.pipeline().toMap().keySet())) {
            try {
                acceptorChannel.pipeline().remove(key);
            } catch (Throwable ignored) {}
        }
        acceptorChannel.releaseInbound();
        acceptorChannel.releaseOutbound();
    }
}
