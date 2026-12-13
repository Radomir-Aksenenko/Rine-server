package rine.paper.nms;

import io.netty.channel.ChannelDuplexHandler;
import io.netty.channel.ChannelHandlerContext;
import io.netty.channel.ChannelPromise;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.entity.Player;
import rine.paper.NativeBridge;

/**
 * Clean PacketEvents-compatible Netty interception adapter over `RineNettyChannel`.
 * Plugins attach typed or raw inbound/outbound `PacketListener`s without needing
 * Mojang reflection facades; detaching restores 0-overhead bypass in Rust.
 */
public final class PacketEventsAdapter {
    private PacketEventsAdapter() {}

    public static final class PacketEvent {
        private final Player player;
        private final PacketFlow flow;
        private Packet<?> packet;
        private boolean cancelled = false;

        PacketEvent(Player player, PacketFlow flow, Packet<?> packet) {
            this.player = player;
            this.flow = flow;
            this.packet = packet;
        }

        public Player getPlayer() { return player; }
        public PacketFlow getFlow() { return flow; }
        public int getPacketId() { return packet.packetId(); }
        public Packet<?> getPacket() { return packet; }
        public void setPacket(Packet<?> replacement) { if (replacement != null) this.packet = replacement; }
        public boolean isCancelled() { return cancelled; }
        public void setCancelled(boolean cancelled) { this.cancelled = cancelled; }
    }

    public interface PacketListener {
        default void onPacketReceive(PacketEvent event) {}
        default void onPacketSend(PacketEvent event) {}
    }

    public static boolean attach(Player player, String handlerName, PacketListener listener) {
        return attachFiltered(player, handlerName, null, null, listener);
    }

    /**
     * Attaches a `PacketListener` with optional Rust-side packet-ID filters (`inboundIds`, `outboundIds`).
     * Non-matching packet IDs bypass JNI completely in Rust at zero overhead.
     */
    public static boolean attachFiltered(
        Player player,
        String handlerName,
        int[] inboundIds,
        int[] outboundIds,
        PacketListener listener
    ) {
        RineNettyChannel ch = channelOf(player);
        if (ch == null || listener == null || handlerName == null) return false;
        if (inboundIds != null) NativeBridge.setPacketInterceptIds(false, inboundIds);
        if (outboundIds != null) NativeBridge.setPacketInterceptIds(true, outboundIds);
        if (ch.pipeline().get(handlerName) != null) {
            ch.pipeline().remove(handlerName);
        }
        ch.pipeline().addBefore("packet_handler", handlerName, new ChannelDuplexHandler() {
            @Override
            public void channelRead(ChannelHandlerContext ctx, Object msg) throws Exception {
                if (msg instanceof Packet<?> pkt) {
                    PacketEvent ev = new PacketEvent(player, PacketFlow.SERVERBOUND, pkt);
                    listener.onPacketReceive(ev);
                    if (ev.isCancelled()) return;
                    super.channelRead(ctx, ev.getPacket());
                    return;
                }
                super.channelRead(ctx, msg);
            }

            @Override
            public void write(ChannelHandlerContext ctx, Object msg, ChannelPromise promise) throws Exception {
                if (msg instanceof Packet<?> pkt) {
                    PacketEvent ev = new PacketEvent(player, PacketFlow.CLIENTBOUND, pkt);
                    listener.onPacketSend(ev);
                    if (ev.isCancelled()) return;
                    super.write(ctx, ev.getPacket(), promise);
                    return;
                }
                super.write(ctx, msg, promise);
            }
        });
        RineNettyChannel.recomputeGlobalInterceptMask();
        return true;
    }

    public static boolean detach(Player player, String handlerName) {
        RineNettyChannel ch = channelOf(player);
        if (ch == null || handlerName == null || ch.pipeline().get(handlerName) == null) return false;
        ch.pipeline().remove(handlerName);
        RineNettyChannel.recomputeGlobalInterceptMask();
        if (RineNettyChannel.currentInterceptMask() == 0) {
            NativeBridge.setPacketInterceptIds(false, null);
            NativeBridge.setPacketInterceptIds(true, null);
        }
        return true;
    }

    public static void setFilterIds(boolean outbound, int[] packetIds) {
        NativeBridge.setPacketInterceptIds(outbound, packetIds);
    }

    private static RineNettyChannel channelOf(Player player) {
        if (player instanceof CraftPlayer cp
            && cp.getHandle() != null
            && cp.getHandle().connection != null
            && cp.getHandle().connection.connection != null) {
            return cp.getHandle().connection.connection.rineChannel();
        }
        return null;
    }
}
