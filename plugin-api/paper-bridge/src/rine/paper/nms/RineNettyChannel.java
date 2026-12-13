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
import io.netty.channel.EventLoop;
import io.netty.channel.embedded.EmbeddedChannel;
import io.netty.util.ReferenceCountUtil;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.RawPacket;
import net.minecraft.network.protocol.game.ClientboundBundlePacket;
import net.minecraft.network.protocol.game.PacketCodec;
import rine.paper.NativeBridge;

import java.lang.reflect.Proxy;
import java.net.InetSocketAddress;
import java.net.SocketAddress;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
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
    private static final InetSocketAddress DEFAULT_REMOTE = new InetSocketAddress("127.0.0.1", 0);
    private static final InetSocketAddress DEFAULT_LOCAL = new InetSocketAddress("127.0.0.1", 25565);
    private static final Set<RineNettyChannel> ALL_CHANNELS = ConcurrentHashMap.newKeySet();
    private static volatile int lastMask = 0;

    private static final class CaptureState {
        boolean syntheticInit = false;

        boolean interceptingInbound = false;
        Packet<?> originalInboundPacket = null;
        Object capturedInbound = null;

        boolean interceptingOutbound = false;
        Packet<?> originalOutboundPacket = null;
        byte[] originalOutboundRaw = null;
        final List<byte[]> capturedOutboundFrames = new ArrayList<>(4);
        boolean outboundModified = false;
    }

    private final String playerName;
    private volatile boolean initialized = false;
    private volatile EventLoop wrappedEventLoop;
    private volatile InetSocketAddress remoteAddr = DEFAULT_REMOTE;
    private volatile InetSocketAddress localAddr = DEFAULT_LOCAL;
    private final CaptureState captureState = new CaptureState();
    private boolean drainingTasks = false;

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

    public void setRemoteAddress(InetSocketAddress addr) {
        if (addr != null) {
            this.remoteAddr = addr;
        }
    }

    public void setLocalAddress(InetSocketAddress addr) {
        if (addr != null) {
            this.localAddr = addr;
        }
    }

    @Override
    public SocketAddress remoteAddress() {
        InetSocketAddress addr = remoteAddr;
        return addr != null ? addr : DEFAULT_REMOTE;
    }

    @Override
    protected SocketAddress remoteAddress0() {
        InetSocketAddress addr = remoteAddr;
        return addr != null ? addr : DEFAULT_REMOTE;
    }

    @Override
    public SocketAddress localAddress() {
        InetSocketAddress addr = localAddr;
        return addr != null ? addr : DEFAULT_LOCAL;
    }

    @Override
    protected SocketAddress localAddress0() {
        InetSocketAddress addr = localAddr;
        return addr != null ? addr : DEFAULT_LOCAL;
    }

    @Override
    public EventLoop eventLoop() {
        EventLoop raw = super.eventLoop();
        if (!initialized || raw == null) {
            return raw;
        }
        EventLoop el = wrappedEventLoop;
        if (el == null) {
            el = (EventLoop) Proxy.newProxyInstance(
                EventLoop.class.getClassLoader(),
                new Class<?>[]{EventLoop.class},
                (proxy, method, args) -> {
                    String mName = method.getName();
                    if ("execute".equals(mName)
                        && args != null && args.length == 1
                        && args[0] instanceof Runnable task) {
                        synchronized (RineNettyChannel.this) {
                            raw.execute(task);
                            drainPendingTasks();
                        }
                        return null;
                    }
                    if ("submit".equals(mName) || mName.startsWith("schedule")) {
                        synchronized (RineNettyChannel.this) {
                            try {
                                Object res = method.invoke(raw, args);
                                drainPendingTasks();
                                return res == raw ? proxy : res;
                            } catch (java.lang.reflect.InvocationTargetException ite) {
                                Throwable cause = ite.getTargetException();
                                throw cause != null ? cause : ite;
                            }
                        }
                    }
                    try {
                        Object res = method.invoke(raw, args);
                        return res == raw ? proxy : res;
                    } catch (java.lang.reflect.InvocationTargetException ite) {
                        Throwable cause = ite.getTargetException();
                        throw cause != null ? cause : ite;
                    }
                }
            );
            wrappedEventLoop = el;
        }
        return el;
    }

    private synchronized void drainPendingTasks() {
        if (drainingTasks) {
            return;
        }
        drainingTasks = true;
        try {
            runPendingTasks();
        } finally {
            drainingTasks = false;
        }
    }

    public synchronized void closeAndUnregister() {
        ALL_CHANNELS.remove(this);
        try {
            finishAndReleaseAll();
        } catch (Throwable ignored) {}
        recomputeGlobalInterceptMask();
    }

    private ChannelPipeline rawPipeline() {
        return super.pipeline();
    }

    public static void clearPluginHandlersAll() {
        for (RineNettyChannel ch : ALL_CHANNELS) {
            if (!ch.initialized) continue;
            ChannelPipeline raw = ch.rawPipeline();
            List<String> toRemove = new ArrayList<>();
            for (Map.Entry<String, ChannelHandler> e : raw) {
                if (!BUILTIN_HANDLERS.contains(e.getKey())) {
                    toRemove.add(e.getKey());
                }
            }
            for (String name : toRemove) {
                try {
                    raw.remove(name);
                } catch (Throwable ignored) {}
            }
        }
        lastMask = 0;
        NativeBridge.setPacketInterceptMask(0);
    }

    public static int currentInterceptMask() {
        return lastMask;
    }

    public static synchronized void recomputeGlobalInterceptMask() {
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
        lastMask = mask;
        NativeBridge.setPacketInterceptMask(mask);
    }

    /**
     * Replays a synthetic Handshake -> LoginSuccess -> LoginAck -> ConfigEnd -> ConfigEndAck sequence
     * through attached plugin pipeline handlers (e.g. PacketEvents) so they initialize their session
     * state up to PLAY without touching Rust or {@link PacketCodec}.
     */
    public synchronized void replaySyntheticHandshakeToPlay(int protocolVersion, UUID uuid, String playerName) {
        boolean hasPluginHandler = false;
        for (Map.Entry<String, ChannelHandler> e : rawPipeline()) {
            if (!BUILTIN_HANDLERS.contains(e.getKey())) {
                hasPluginHandler = true;
                break;
            }
        }
        if (!hasPluginHandler) {
            return;
        }

        UUID safeUuid = uuid != null ? uuid : new UUID(0L, 0L);
        String rawName = (playerName != null && !playerName.isEmpty())
            ? playerName
            : (this.playerName != null && !this.playerName.isEmpty() ? this.playerName : "Player");
        String safeName = rawName.length() > 16 ? rawName.substring(0, 16) : rawName;

        CaptureState st = captureState;
        boolean prevSynthetic = st.syntheticInit;
        st.syntheticInit = true;
        try {
            // 1. Inbound HANDSHAKE: [VarInt 0x00][VarInt protocolVersion][VarInt+UTF8 "127.0.0.1"][u16 25570][VarInt 2 (LOGIN)]
            ByteBuf handshake = Unpooled.buffer();
            writeVarInt(handshake, 0x00);
            writeVarInt(handshake, protocolVersion);
            writeUtf(handshake, "127.0.0.1");
            handshake.writeShort(25570);
            writeVarInt(handshake, 2);
            pipeline().fireChannelRead(handshake);
            pipeline().fireChannelReadComplete();
            drainPendingTasks();

            // 2. Outbound LOGIN_SUCCESS (26.3 >= V_26_2): [VarInt 0x02][long msb][long lsb][VarInt+UTF8 name][VarInt 0][long msb][long lsb]
            ByteBuf loginSuccess = Unpooled.buffer();
            writeVarInt(loginSuccess, 0x02);
            loginSuccess.writeLong(safeUuid.getMostSignificantBits());
            loginSuccess.writeLong(safeUuid.getLeastSignificantBits());
            writeUtf(loginSuccess, safeName);
            writeVarInt(loginSuccess, 0);
            loginSuccess.writeLong(safeUuid.getMostSignificantBits());
            loginSuccess.writeLong(safeUuid.getLeastSignificantBits());
            writeAndFlush(loginSuccess);
            drainPendingTasks();

            // 3. Inbound LOGIN_SUCCESS_ACK: [VarInt 0x03]
            ByteBuf loginAck = Unpooled.buffer();
            writeVarInt(loginAck, 0x03);
            pipeline().fireChannelRead(loginAck);
            pipeline().fireChannelReadComplete();
            drainPendingTasks();

            // 4. Outbound CONFIGURATION_END: [VarInt 0x03]
            ByteBuf configEnd = Unpooled.buffer();
            writeVarInt(configEnd, 0x03);
            writeAndFlush(configEnd);
            drainPendingTasks();

            // 5. Inbound CONFIGURATION_END_ACK: [VarInt 0x03]
            ByteBuf configEndAck = Unpooled.buffer();
            writeVarInt(configEndAck, 0x03);
            pipeline().fireChannelRead(configEndAck);
            pipeline().fireChannelReadComplete();
            drainPendingTasks();
        } finally {
            st.syntheticInit = prevSynthetic;
        }
    }

    private static void writeVarInt(ByteBuf buf, int value) {
        while ((value & ~0x7F) != 0) {
            buf.writeByte((value & 0x7F) | 0x80);
            value >>>= 7;
        }
        buf.writeByte(value);
    }

    private static void writeUtf(ByteBuf buf, String s) {
        byte[] bytes = s.getBytes(StandardCharsets.UTF_8);
        writeVarInt(buf, bytes.length);
        buf.writeBytes(bytes);
    }

    /**
     * Feeds a raw inbound play packet (`[varint id][payload]`) from Rust through the Netty pipeline.
     * Returns `null` if cancelled, `byte[0]` if allowed unchanged, or modified bytes if mutated.
     */
    public synchronized byte[] fireRustInbound(byte[] raw) {
        CaptureState st = captureState;
        st.interceptingInbound = true;
        st.originalInboundPacket = null;
        st.capturedInbound = null;
        try {
            ByteBuf buf = Unpooled.wrappedBuffer(raw);
            pipeline().fireChannelRead(buf);
            pipeline().fireChannelReadComplete();
            if (st.capturedInbound == null) {
                return null; // cancelled by a plugin handler
            }
            if (st.capturedInbound == st.originalInboundPacket) {
                if (st.originalInboundPacket instanceof RawPacket rp && !rp.isModified()) {
                    return ALLOW_UNCHANGED;
                }
            }
            if (st.capturedInbound instanceof Packet<?> pkt) {
                byte[] out = pkt.encodeFull();
                return Arrays.equals(out, raw) ? ALLOW_UNCHANGED : out;
            }
            if (st.capturedInbound instanceof ByteBuf bb) {
                byte[] out = new byte[bb.readableBytes()];
                bb.getBytes(bb.readerIndex(), out);
                bb.release();
                st.capturedInbound = null;
                return out;
            }
            return ALLOW_UNCHANGED;
        } finally {
            st.interceptingInbound = false;
            st.originalInboundPacket = null;
            ReferenceCountUtil.release(st.capturedInbound);
            st.capturedInbound = null;
        }
    }

    /**
     * Feeds a raw outbound play packet (`[varint id][payload]`) from Rust through the Netty pipeline.
     * Returns `null` if cancelled, `byte[0]` if allowed unchanged, or modified bytes if mutated.
     */
    public synchronized byte[] fireRustOutbound(byte[] raw) {
        CaptureState st = captureState;
        st.interceptingOutbound = true;
        st.originalOutboundPacket = null;
        st.originalOutboundRaw = raw;
        st.capturedOutboundFrames.clear();
        st.outboundModified = false;
        try {
            Packet<?> decoded = PacketCodec.decode(PacketFlow.CLIENTBOUND, raw);
            st.originalOutboundPacket = decoded;
            writeAndFlush(decoded);
            if (st.capturedOutboundFrames.isEmpty()) {
                return null; // cancelled by a plugin handler
            }
            if (st.capturedOutboundFrames.size() == 1) {
                byte[] single = st.capturedOutboundFrames.get(0);
                return Arrays.equals(single, raw) ? ALLOW_UNCHANGED : single;
            }
            for (byte[] frame : st.capturedOutboundFrames) {
                NativeBridge.sendRawPacket(playerName, frame);
            }
            return null;
        } finally {
            st.interceptingOutbound = false;
            st.originalOutboundPacket = null;
            st.originalOutboundRaw = null;
            st.capturedOutboundFrames.clear();
            st.outboundModified = false;
        }
    }

    /** Sends a synthetic NMS packet from a plugin (ProtocolLib, Citizens, GrimAC) straight to Rust. */
    public synchronized void sendPluginPacket(Packet<?> packet) {
        if (packet == null) return;
        CaptureState st = captureState;
        boolean prev = st.interceptingOutbound;
        st.interceptingOutbound = false;
        try {
            writeAndFlush(packet);
        } finally {
            st.interceptingOutbound = prev;
        }
    }

    private final class InboundDecoder extends ChannelInboundHandlerAdapter {
        @Override
        public void channelRead(ChannelHandlerContext ctx, Object msg) {
            CaptureState st = captureState;
            if (msg instanceof ByteBuf bb) {
                try {
                    if (st.syntheticInit || !bb.isReadable()) {
                        return;
                    }
                    Packet<?> pkt = PacketCodec.decode(PacketFlow.SERVERBOUND, bb);
                    if (st.interceptingInbound) {
                        st.originalInboundPacket = pkt;
                    }
                    ctx.fireChannelRead(pkt);
                } finally {
                    bb.release();
                }
            } else {
                if (st.syntheticInit) {
                    ReferenceCountUtil.release(msg);
                    return;
                }
                ctx.fireChannelRead(msg);
            }
        }
    }

    private final class PacketHandlerTerminal extends ChannelInboundHandlerAdapter {
        @Override
        public void channelRead(ChannelHandlerContext ctx, Object msg) {
            CaptureState st = captureState;
            if (st.syntheticInit) {
                ReferenceCountUtil.release(msg);
                return;
            }
            if (st.interceptingInbound) {
                ReferenceCountUtil.release(st.capturedInbound);
                st.capturedInbound = msg;
            } else if (msg instanceof Packet<?> pkt) {
                // Synthetic inbound packet injected by plugin (e.g. ProtocolLib.receiveClientPacket)
                NativeBridge.injectInboundPacket(playerName, pkt.encodeFull());
            } else if (msg instanceof ByteBuf bb) {
                byte[] bytes;
                try {
                    bytes = new byte[bb.readableBytes()];
                    bb.readBytes(bytes);
                } finally {
                    bb.release();
                }
                NativeBridge.injectInboundPacket(playerName, bytes);
            } else {
                ReferenceCountUtil.release(msg);
            }
        }
    }

    private final class OutboundEncoder extends ChannelOutboundHandlerAdapter {
        @Override
        public void write(ChannelHandlerContext ctx, Object msg, ChannelPromise promise) throws Exception {
            CaptureState st = captureState;
            if (msg instanceof ClientboundBundlePacket bundle) {
                List<Packet<?>> subs = new ArrayList<>();
                for (Packet<?> sub : bundle.subPackets()) {
                    if (sub != null) {
                        subs.add(sub);
                    }
                }
                if (subs.isEmpty()) {
                    promise.trySuccess();
                    return;
                }
                if (st.interceptingOutbound) {
                    st.outboundModified = true;
                }
                ctx.write(Unpooled.wrappedBuffer(new byte[]{0x00}), ctx.voidPromise());
                for (int i = 0; i < subs.size(); i++) {
                    ctx.write(Unpooled.wrappedBuffer(subs.get(i).encodeFull()), ctx.voidPromise());
                }
                ctx.write(Unpooled.wrappedBuffer(new byte[]{0x00}), promise);
            } else if (msg instanceof Packet<?> pkt) {
                byte[] encoded;
                if (st.interceptingOutbound
                    && pkt == st.originalOutboundPacket
                    && st.originalOutboundRaw != null
                    && pkt instanceof RawPacket rp
                    && !rp.isModified()) {
                    encoded = st.originalOutboundRaw;
                } else {
                    if (st.interceptingOutbound) {
                        st.outboundModified = true;
                    }
                    encoded = pkt.encodeFull();
                }
                ctx.write(Unpooled.wrappedBuffer(encoded), promise);
            } else if (msg instanceof ByteBuf bb) {
                if (st.interceptingOutbound) st.outboundModified = true;
                ctx.write(bb, promise);
            } else {
                ctx.write(msg, promise);
            }
        }
    }

    private final class OutboundSink extends ChannelOutboundHandlerAdapter {
        @Override
        public void write(ChannelHandlerContext ctx, Object msg, ChannelPromise promise) {
            CaptureState st = captureState;
            if (st.syntheticInit) {
                ReferenceCountUtil.release(msg);
                promise.trySuccess();
                return;
            }
            if (msg instanceof ByteBuf bb) {
                byte[] out;
                try {
                    out = new byte[bb.readableBytes()];
                    bb.readBytes(out);
                } finally {
                    bb.release();
                }
                if (st.interceptingOutbound) {
                    st.capturedOutboundFrames.add(out);
                } else {
                    NativeBridge.sendRawPacket(playerName, out);
                }
            } else {
                ReferenceCountUtil.release(msg);
            }
            promise.trySuccess();
        }
    }
}
