package net.minecraft.network;

import io.netty.channel.Channel;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import rine.paper.nms.RineNettyChannel;

import java.net.InetSocketAddress;
import java.net.SocketAddress;

/**
 * Vanilla 26.3 `net.minecraft.network.Connection`.
 * Exposes `public Channel channel;` — the exact field reflected by ProtocolLib, PacketEvents, and GrimAC.
 */
public class Connection {
    public Channel channel;
    private final PacketFlow receiving;
    private final RineNettyChannel rineChannel;
    private volatile SocketAddress address = new InetSocketAddress("127.0.0.1", 0);
    private boolean connected = true;

    public Connection(PacketFlow receiving, String playerName) {
        this.receiving = receiving;
        this.rineChannel = new RineNettyChannel(playerName);
        this.channel = this.rineChannel;
    }

    public RineNettyChannel rineChannel() { return rineChannel; }
    public PacketFlow getReceiving() { return receiving; }
    public SocketAddress getRemoteAddress() { return address; }
    public void setRemoteAddress(InetSocketAddress addr) { if (addr != null) this.address = addr; }
    public boolean isConnected() { return connected && channel != null && channel.isOpen(); }

    public void send(Packet<?> packet) {
        if (packet != null && rineChannel != null) {
            rineChannel.sendPluginPacket(packet);
        }
    }

    public void disconnect() {
        connected = false;
        if (rineChannel != null) {
            rineChannel.closeAndUnregister();
        }
    }
}
