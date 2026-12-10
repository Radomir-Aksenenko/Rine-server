package rine.paper.nms;

import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import io.netty.channel.ChannelHandler;
import io.netty.channel.ChannelHandlerContext;
import io.netty.channel.ChannelInboundHandler;
import io.netty.channel.ChannelInboundHandlerAdapter;
import io.netty.channel.ChannelOutboundHandler;
import io.netty.channel.ChannelOutboundHandlerAdapter;
import io.netty.channel.ChannelPipeline;
import io.netty.channel.ChannelPromise;
import io.netty.channel.embedded.EmbeddedChannel;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.RawPacket;
import net.minecraft.network.protocol.game.PacketCodec;
import rine.paper.NativeBridge;

import java.lang.reflect.Proxy;

import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Real Netty 4.2 `Channel` (`EmbeddedChannel`) bridging Rine's Rust TCP loop to
 * ProtocolLib / GrimAC / PacketEvents / Citizens handlers.
 *
 * Exposes standard Vanilla/Paper handler names:
 * `splitter`, `decompress`, `decoder`, `prepender`, `compress`, `encoder`, `packet_handler`.
 * Automatically notifies Rust via `NativeBridge.setPacketInterceptMask` when any plugin
 * attaches or removes a custom Netty handler (0 overhead when no handler is attached).
 */
public final class RineNettyChannel extends EmbeddedChannel {
    private static final Set<String> BUILTIN_HANDLERS = Set.of(
        "splitter", "decompress", "decoder",
        "prepender", "compress", "encoder",
        "packet_handler"
    );
    private static final byte[] ALLOW_UNCHANGED = new byte[0];
    private static final Set<RineNettyChannel> ALL_CHANNELS = ConcurrentHashMap.newKeySet();

    private final String playerName;
    private volatile boolean initialized = false;
    private volatile ChannelPipeline watchedPipeline;

    // Single-threaded per-call capture slots (runs on the rine-plugin thread)
    private boolean interceptingInbound = false;
    private Packet<?> originalInboundPacket = null;
    private Object capturedInbound = null;

    private boolean interceptingOutbound = false;
    private Packet<?> originalOutboundPacket = null;
    private byte[] capturedOutboundBytes = null;
    private boolean outboundModified = false;

    public RineNettyChannel(String playerName) {
        super();
        this.playerName = playerName;
        ChannelPipeline p = pipeline();
        // Exact Vanilla pipeline layout so addBefore("packet_handler", ...) / addAfter("decoder", ...) work identically
        p.addLast("splitter", new ChannelInboundHandlerAdapter());
        p.addLast("decompress", new ChannelInboundHandlerAdapter());
        p.addLast("decoder", new InboundDecoder());
        p.addLast("prepender", new OutboundSink());
        p.addLast("compress", new ChannelOutboundHandlerAdapter());
        p.addLast("encoder", new OutboundEncoder());
        p.addLast("packet_handler", new PacketHandlerTerminal());
        this.initialized = true;
        ALL_CHANNELS.add(this);
        recomputeGlobalInterceptMask();
    }

    public String playerName() { return playerName; }

    @Override
    public ChannelPipeline pipeline() {
        ChannelPipeline raw = super.pipeline();
        if (!initialized) return raw;
        ChannelPipeline wp = watchedPipeline;
        if (wp == null) {
            wp = (ChannelPipeline) Proxy.newProxyInstance(
                ChannelPipeline.class.getClassLoader(),
                new Class<?>[]{ChannelPipeline.class},
                (proxy, method, args) -> {
                    Object res = method.invoke(raw, args);
                    String n = method.getName();
                    if (n.startsWith("add") || n.startsWith("remove") || n.startsWith("replace")) {
                        recomputeGlobalInterceptMask();
                    }
                    return res == raw ? proxy : res;
                }
            );
            watchedPipeline = wp;
        }
        return wp;
    }

    public void closeAndUnregister() {
        ALL_CHANNELS.remove(this);
        try {
            finishAndReleaseAll();
        } catch (Throwable ignored) {}
        recomputeGlobalInterceptMask();
    }

    public static void recomputeGlobalInterceptMask() {
        int mask = 0;
        for (RineNettyChannel ch : ALL_CHANNELS) {
            if (!ch.initialized) continue;
            for (Map.Entry<String, ChannelHandler> e : ch.pipeline()) {
                if (BUILTIN_HANDLERS.contains(e.getKey())) continue;
                ChannelHandler h = e.getValue();
                if (h instanceof ChannelInboundHandler) mask |= 1;
                if (h instanceof ChannelOutboundHandler) mask |= 2;
            }
            if (mask == 3) break;
        }
        NativeBridge.setPacketInterceptMask(mask);
    }

    /**
     * Feeds a raw inbound play packet (`[varint id][payload]`) from Rust through the Netty pipeline.
     * Returns `null` if cancelled, `byte[0]` if allowed unchanged, or modified bytes if mutated.
     */
    public byte[] fireRustInbound(byte[] raw) {
        interceptingInbound = true;
        originalInboundPacket = null;
        capturedInbound = null;
        try {
            ByteBuf buf = Unpooled.wrappedBuffer(raw);
            pipeline().fireChannelRead(buf);
            pipeline().fireChannelReadComplete();
            if (capturedInbound == null) {
                return null; // cancelled by a plugin handler
            }
            if (capturedInbound == originalInboundPacket) {
                if (originalInboundPacket instanceof RawPacket rp && !rp.isModified()) {
                    return ALLOW_UNCHANGED;
                }
            }
            if (capturedInbound instanceof Packet<?> pkt) {
                byte[] out = pkt.encodeFull();
                return java.util.Arrays.equals(out, raw) ? ALLOW_UNCHANGED : out;
            }
            if (capturedInbound instanceof ByteBuf bb) {
                byte[] out = new byte[bb.readableBytes()];
                bb.getBytes(bb.readerIndex(), out);
                bb.release();
                return out;
            }
            return ALLOW_UNCHANGED;
        } finally {
            interceptingInbound = false;
            originalInboundPacket = null;
            capturedInbound = null;
        }
    }

    /**
     * Feeds a raw outbound play packet (`[varint id][payload]`) from Rust through the Netty pipeline.
     * Returns `null` if cancelled, `byte[0]` if allowed unchanged, or modified bytes if mutated.
     */
    public byte[] fireRustOutbound(byte[] raw) {
        interceptingOutbound = true;
        capturedOutboundBytes = null;
        outboundModified = false;
        try {
            Packet<?> decoded = PacketCodec.decode(PacketFlow.CLIENTBOUND, raw);
            originalOutboundPacket = decoded;
            writeAndFlush(decoded);
            if (capturedOutboundBytes == null) {
                return null; // cancelled by a plugin handler
            }
            if (!outboundModified || java.util.Arrays.equals(capturedOutboundBytes, raw)) {
                return ALLOW_UNCHANGED;
            }
            return capturedOutboundBytes;
        } finally {
            interceptingOutbound = false;
            originalOutboundPacket = null;
            capturedOutboundBytes = null;
            outboundModified = false;
        }
    }

    /** Sends a synthetic NMS packet from a plugin (ProtocolLib, Citizens, GrimAC) straight to Rust. */
    public void sendPluginPacket(Packet<?> packet) {
        if (packet == null) return;
        writeAndFlush(packet);
    }

    private final class InboundDecoder extends ChannelInboundHandlerAdapter {
        @Override
        public void channelRead(ChannelHandlerContext ctx, Object msg) {
            if (msg instanceof ByteBuf bb) {
                try {
                    Packet<?> pkt = PacketCodec.decode(PacketFlow.SERVERBOUND, bb);
                    if (interceptingInbound) {
                        originalInboundPacket = pkt;
                    }
                    ctx.fireChannelRead(pkt);
                } finally {
                    bb.release();
                }
            } else {
                ctx.fireChannelRead(msg);
            }
        }
    }

    private final class PacketHandlerTerminal extends ChannelInboundHandlerAdapter {
        @Override
        public void channelRead(ChannelHandlerContext ctx, Object msg) {
            if (interceptingInbound) {
                capturedInbound = msg;
            } else if (msg instanceof Packet<?> pkt) {
                // Synthetic inbound packet injected by plugin (e.g. ProtocolLib.receiveClientPacket)
                NativeBridge.injectInboundPacket(playerName, pkt.encodeFull());
            } else if (msg instanceof ByteBuf bb) {
                byte[] bytes = new byte[bb.readableBytes()];
                bb.readBytes(bytes);
                bb.release();
                NativeBridge.injectInboundPacket(playerName, bytes);
            }
        }
    }

    private final class OutboundEncoder extends ChannelOutboundHandlerAdapter {
        @Override
        public void write(ChannelHandlerContext ctx, Object msg, ChannelPromise promise) throws Exception {
            if (msg instanceof Packet<?> pkt) {
                if (interceptingOutbound) {
                    if (pkt != originalOutboundPacket || !(pkt instanceof RawPacket rp && !rp.isModified())) {
                        outboundModified = true;
                    }
                }
                byte[] encoded = pkt.encodeFull();
                ctx.write(Unpooled.wrappedBuffer(encoded), promise);
            } else if (msg instanceof ByteBuf bb) {
                if (interceptingOutbound) outboundModified = true;
                ctx.write(bb, promise);
            } else {
                ctx.write(msg, promise);
            }
        }
    }

    private final class OutboundSink extends ChannelOutboundHandlerAdapter {
        @Override
        public void write(ChannelHandlerContext ctx, Object msg, ChannelPromise promise) {
            if (msg instanceof ByteBuf bb) {
                byte[] out = new byte[bb.readableBytes()];
                bb.readBytes(out);
                bb.release();
                if (interceptingOutbound) {
                    capturedOutboundBytes = out;
                } else {
                    NativeBridge.sendRawPacket(playerName, out);
                }
            }
            promise.trySuccess();
        }
    }
}
