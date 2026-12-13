package rine.paper;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ConcurrentLinkedQueue;

/**
 * Direct JNI bridge to Rust (`crates/rine-plugin`).
 * Native methods are registered by Rust via `RegisterNatives` on JVM startup.
 * Includes fast zero-JSON binary channels for Netty raw packets and FAWE bulk chunk sections.
 */
public final class NativeBridge {
    private static volatile boolean nativeReady = false;
    private static final ConcurrentLinkedQueue<String> FALLBACK_ACTIONS = new ConcurrentLinkedQueue<>();
    private static final java.util.concurrent.atomic.AtomicInteger FALLBACK_EID =
        new java.util.concurrent.atomic.AtomicInteger(-1);

    private NativeBridge() {}

    public static void markNativeReady() {
        nativeReady = true;
    }

    public static boolean isNativeReady() {
        return nativeReady;
    }

    private static native void nativePushAction(String actionJson);
    private static native String nativeQuerySync(String queryJson);
    private static native boolean nativeHasPermission(String subject, boolean isOp, String permission);
    private static native boolean nativeHasPermissionWithDefault(String subject, boolean isOp, int defaultKind, String permission);
    private static native void nativeSetPacketInterceptMask(int mask);
    private static native void nativeSendRawPacket(String player, byte[] rawPacket);
    private static native void nativeInjectInboundPacket(String player, byte[] rawPacket);
    private static native short[] nativeGetSectionBlocks(String dim, int cx, int sectionY, int cz);
    private static native void nativeSetSectionBlocks(String dim, int cx, int sectionY, int cz, short[] states, boolean notifyClients);
    private static native void nativeSetBlocksBulk(String dim, int[] xyz, short[] states, boolean notifyClients);
    private static native int nativeResolveBlockStateId(String spec);
    private static native String nativeBlockStateName(int stateId);
    private static native void nativeSetPacketInterceptIds(boolean outbound, int[] packetIds);
    private static native int nativeAllocEntityId();
    private static native byte[] nativeGetSectionBiomes(String dim, int cx, int sectionY, int cz);
    private static native void nativeSetSectionBiomes(String dim, int cx, int sectionY, int cz, byte[] biomes, boolean notifyClients);
    private static native byte[] nativeGetSectionLight(String dim, int cx, int sectionY, int cz, boolean sky);
    private static native void nativeSetSectionLight(String dim, int cx, int sectionY, int cz, boolean sky, byte[] data, boolean notifyClients);
    private static native void nativeRelightChunks(String dim, long[] packedPos, boolean notifyClients);
    private static native int[] nativeGetHeightmap(String dim, int cx, int cz, int kind);
    private static native long[] nativeGetLoadedChunks(String dim);
    private static native int nativeResolveBiomeId(String key);
    private static native String nativeBiomeName(int id);

    public static void pushAction(String actionJson) {
        if (nativeReady) {
            nativePushAction(actionJson);
        } else {
            FALLBACK_ACTIONS.add(actionJson);
        }
    }

    public static String querySync(String queryJson) {
        if (nativeReady) {
            String res = nativeQuerySync(queryJson);
            return res != null ? res : "{\"result\":\"not_found\"}";
        }
        return "{\"result\":\"not_found\"}";
    }

    public static boolean hasPermission(String subject, boolean isOp, String permission) {
        if (nativeReady) {
            return nativeHasPermission(subject, isOp, permission);
        }
        return isOp;
    }

    public static boolean hasPermissionWithDefault(String subject, boolean isOp, int defaultKind, String permission) {
        if (nativeReady) {
            return nativeHasPermissionWithDefault(subject, isOp, defaultKind, permission);
        }
        return switch (defaultKind) {
            case 1 -> true;
            case 2 -> false;
            case 4 -> !isOp;
            default -> isOp;
        };
    }

    public static void setPacketInterceptMask(int mask) {
        if (nativeReady) {
            nativeSetPacketInterceptMask(mask);
        }
    }

    public static void setPacketInterceptIds(boolean outbound, int[] packetIds) {
        if (nativeReady) {
            nativeSetPacketInterceptIds(outbound, packetIds);
        }
    }

    public static int allocEntityId() {
        if (nativeReady) {
            return nativeAllocEntityId();
        }
        return FALLBACK_EID.getAndDecrement();
    }

    public static void sendRawPacket(String player, byte[] rawPacket) {
        if (nativeReady && player != null && rawPacket != null && rawPacket.length > 0) {
            nativeSendRawPacket(player, rawPacket);
        }
    }

    public static void injectInboundPacket(String player, byte[] rawPacket) {
        if (nativeReady && player != null && rawPacket != null && rawPacket.length > 0) {
            nativeInjectInboundPacket(player, rawPacket);
        }
    }

    public static short[] getSectionBlocks(String dim, int cx, int sectionY, int cz) {
        if (nativeReady) {
            return nativeGetSectionBlocks(dim, cx, sectionY, cz);
        }
        return null;
    }

    public static void setSectionBlocks(String dim, int cx, int sectionY, int cz, short[] states, boolean notifyClients) {
        if (nativeReady && states != null && states.length == 4096) {
            nativeSetSectionBlocks(dim, cx, sectionY, cz, states, notifyClients);
        }
    }

    public static void setBlocksBulk(String dim, int[] xyz, short[] states, boolean notifyClients) {
        if (nativeReady && xyz != null && states != null && xyz.length == states.length * 3) {
            nativeSetBlocksBulk(dim, xyz, states, notifyClients);
        }
    }

    public static int resolveBlockStateId(String spec) {
        if (nativeReady && spec != null) {
            return nativeResolveBlockStateId(spec);
        }
        return "minecraft:air".equals(spec) ? 0 : -1;
    }

    public static String blockStateName(int stateId) {
        if (nativeReady) {
            String s = nativeBlockStateName(stateId);
            return s != null ? s : "minecraft:air";
        }
        return stateId == 0 ? "minecraft:air" : "minecraft:stone";
    }

    public static byte[] getSectionBiomes(String dim, int cx, int sectionY, int cz) {
        if (nativeReady) {
            return nativeGetSectionBiomes(dim, cx, sectionY, cz);
        }
        return null;
    }

    public static void setSectionBiomes(String dim, int cx, int sectionY, int cz, byte[] biomes, boolean notifyClients) {
        if (nativeReady && biomes != null && biomes.length == 64) {
            nativeSetSectionBiomes(dim, cx, sectionY, cz, biomes, notifyClients);
        }
    }

    public static byte[] getSectionLight(String dim, int cx, int sectionY, int cz, boolean sky) {
        if (nativeReady) {
            return nativeGetSectionLight(dim, cx, sectionY, cz, sky);
        }
        return null;
    }

    public static void setSectionLight(String dim, int cx, int sectionY, int cz, boolean sky, byte[] data, boolean notifyClients) {
        if (nativeReady && data != null && data.length == 2048) {
            nativeSetSectionLight(dim, cx, sectionY, cz, sky, data, notifyClients);
        }
    }

    public static void relightChunks(String dim, long[] packedPos, boolean notifyClients) {
        if (nativeReady && packedPos != null && packedPos.length > 0) {
            nativeRelightChunks(dim, packedPos, notifyClients);
        }
    }

    public static int[] getHeightmap(String dim, int cx, int cz, int kind) {
        if (nativeReady) {
            return nativeGetHeightmap(dim, cx, cz, kind);
        }
        return null;
    }

    public static long[] getLoadedChunks(String dim) {
        if (nativeReady) {
            long[] res = nativeGetLoadedChunks(dim);
            return res != null ? res : new long[0];
        }
        return new long[0];
    }

    public static int resolveBiomeId(String key) {
        if (nativeReady && key != null) {
            return nativeResolveBiomeId(key);
        }
        return "minecraft:plains".equals(key) ? 0 : -1;
    }

    public static String biomeName(int id) {
        if (nativeReady) {
            String s = nativeBiomeName(id);
            return s != null ? s : "minecraft:plains";
        }
        return "minecraft:plains";
    }

    public static List<String> drainFallbackActions() {
        List<String> out = new ArrayList<>();
        String s;
        while ((s = FALLBACK_ACTIONS.poll()) != null) {
            out.add(s);
        }
        return out;
    }
}
