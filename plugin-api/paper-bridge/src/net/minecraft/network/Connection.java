package net.minecraft.network;

import io.netty.channel.Channel;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.RawPacket;
import net.minecraft.network.protocol.game.ClientboundBundlePacket;
import net.minecraft.network.protocol.game.PacketIds;
import rine.paper.nms.RineNettyChannel;

import java.net.InetSocketAddress;
import java.net.SocketAddress;
import java.util.UUID;

/**
 * Vanilla 26.3 `net.minecraft.network.Connection`.
 * Exposes `public Channel channel;` — the exact field reflected by ProtocolLib, PacketEvents, GSit, and GrimAC.
 */
public class Connection {
    public Channel channel;
    private final PacketFlow receiving;
    private final RineNettyChannel rineChannel;
    private final UUID uuid;
    private volatile SocketAddress address;
    private boolean connected = true;

    public Connection(PacketFlow receiving, String playerName) {
        this(receiving, playerName, null, new InetSocketAddress("127.0.0.1", 0));
    }

    public Connection(PacketFlow receiving, String playerName, UUID uuid) {
        this(receiving, playerName, uuid, new InetSocketAddress("127.0.0.1", 0));
    }

    public Connection(PacketFlow receiving, String playerName, UUID uuid, InetSocketAddress address) {
        this.receiving = receiving;
        this.uuid = uuid;
        InetSocketAddress resolved = address != null ? address : new InetSocketAddress("127.0.0.1", 0);
        this.address = resolved;
        this.rineChannel = new RineNettyChannel(playerName);
        this.rineChannel.setRemoteAddress(resolved);
        this.channel = this.rineChannel;
    }

    public RineNettyChannel rineChannel() { return rineChannel; }
    public PacketFlow getReceiving() { return receiving; }
    public UUID getUuid() { return uuid; }
    public SocketAddress getRemoteAddress() { return address; }
    public void setRemoteAddress(InetSocketAddress addr) {
        if (addr != null) {
            this.address = addr;
            if (this.rineChannel != null) {
                this.rineChannel.setRemoteAddress(addr);
            }
        }
    }
    public boolean isConnected() { return connected && channel != null && channel.isOpen(); }

    public void send(Packet<?> packet) {
        if (packet == null || rineChannel == null) return;
        if (packet instanceof ClientboundBundlePacket bundle) {
            RawPacket delim = new RawPacket(PacketIds.C_BUNDLE_DELIMITER, PacketFlow.CLIENTBOUND, new byte[0]);
            rineChannel.sendPluginPacket(delim);
            for (Packet<?> sub : bundle.subPackets()) {
                send(sub);
            }
            rineChannel.sendPluginPacket(delim);
            return;
        }
        rineChannel.sendPluginPacket(packet);
    }

    public void disconnect() {
        connected = false;
        if (rineChannel != null) {
            rineChannel.closeAndUnregister();
        }
    }
}
