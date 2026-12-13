package net.minecraft.network.protocol.game;

import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import net.minecraft.core.BlockPos;
import net.minecraft.core.RegistryAccess;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.RawPacket;
import net.minecraft.world.level.block.state.BlockState;

/** Decodes raw Protocol 777 `[varint id][payload]` frames into typed NMS `Packet<?>` instances. */
public final class PacketCodec {
    private PacketCodec() {}

    public static Packet<?> decode(PacketFlow flow, ByteBuf in) {
        FriendlyByteBuf fbuf = new FriendlyByteBuf(in);
        int id = fbuf.readVarInt();
        int payloadStart = in.readerIndex();
        try {
            Packet<?> decoded = null;
            if (flow == PacketFlow.SERVERBOUND) {
                switch (id) {
                    case PacketIds.S_ACCEPT_TELEPORTATION ->
                        decoded = new CorePlayPackets.ServerboundAcceptTeleportationPacket(fbuf.readVarInt());
                    case PacketIds.S_CHAT_COMMAND ->
                        decoded = new CorePlayPackets.ServerboundChatCommandPacket(fbuf.readUtf());
                    case PacketIds.S_CUSTOM_PAYLOAD -> {
                        String ch = fbuf.readUtf();
                        byte[] rest = new byte[in.readableBytes()];
                        in.readBytes(rest);
                        decoded = new CorePlayPackets.CustomPayloadPacket(flow, ch, rest);
                    }
                    case PacketIds.S_KEEP_ALIVE ->
                        decoded = new CorePlayPackets.ServerboundKeepAlivePacket(fbuf.readLong());
                    case PacketIds.S_MOVE_PLAYER_POS,
                         PacketIds.S_MOVE_PLAYER_POS_ROT,
                         PacketIds.S_MOVE_PLAYER_ROT,
                         PacketIds.S_MOVE_PLAYER_STATUS_ONLY ->
                        decoded = ServerboundMovePlayerPacket.decode(id, fbuf);
                    case PacketIds.S_SET_CARRIED_ITEM ->
                        decoded = new CorePlayPackets.ServerboundSetCarriedItemPacket(fbuf.readShort());
                    default -> {}
                }
            } else {
                switch (id) {
                    case PacketIds.C_BLOCK_UPDATE -> {
                        BlockPos pos = fbuf.readBlockPos();
                        BlockState st = BlockState.byId(fbuf.readVarInt());
                        decoded = new ClientboundBlockUpdatePacket(pos, st);
                    }
                    case PacketIds.C_CUSTOM_PAYLOAD -> {
                        String ch = fbuf.readUtf();
                        byte[] rest = new byte[in.readableBytes()];
                        in.readBytes(rest);
                        decoded = new CorePlayPackets.CustomPayloadPacket(flow, ch, rest);
                    }
                    case PacketIds.C_KEEP_ALIVE ->
                        decoded = new CorePlayPackets.ClientboundKeepAlivePacket(fbuf.readLong());
                    case PacketIds.C_REMOVE_ENTITIES -> {
                        int count = fbuf.readVarInt();
                        int[] ids = new int[count];
                        for (int i = 0; i < count; i++) ids[i] = fbuf.readVarInt();
                        decoded = new ClientboundRemoveEntitiesPacket(ids);
                    }
                    case PacketIds.C_ROTATE_HEAD ->
                        decoded = new ClientboundRotateHeadPacket(fbuf.readVarInt(), fbuf.readByte());
                    case PacketIds.C_SET_ENTITY_DATA ->
                        decoded = ClientboundSetEntityDataPacket.decode(
                            new RegistryFriendlyByteBuf(in, RegistryAccess.EMPTY)
                        );
                    case PacketIds.C_SET_ENTITY_MOTION -> {
                        int eid = fbuf.readVarInt();
                        double[] mv = fbuf.readLpVec3();
                        decoded = new CorePlayPackets.ClientboundSetEntityMotionPacket(eid, mv[0], mv[1], mv[2]);
                    }
                    case PacketIds.C_SET_HEALTH ->
                        decoded = new CorePlayPackets.ClientboundSetHealthPacket(
                            fbuf.readFloat(), fbuf.readVarInt(), fbuf.readFloat()
                        );
                    case PacketIds.C_SET_TIME -> {
                        long gameTime = fbuf.readLong();
                        int n = fbuf.readVarInt();
                        java.util.List<CorePlayPackets.ClientboundSetTimePacket.ClockUpdate> clocks = new java.util.ArrayList<>(n);
                        for (int i = 0; i < n; i++) {
                            clocks.add(new CorePlayPackets.ClientboundSetTimePacket.ClockUpdate(
                                fbuf.readVarInt(), fbuf.readVarLong(), fbuf.readFloat(), fbuf.readFloat()
                            ));
                        }
                        decoded = new CorePlayPackets.ClientboundSetTimePacket(gameTime, clocks);
                    }
                    case PacketIds.C_SYSTEM_CHAT ->
                        decoded = ClientboundSystemChatPacket.decode(fbuf);
                    default -> {}
                }
            }
            if (decoded != null && in.readableBytes() == 0) {
                return decoded;
            }
            in.readerIndex(payloadStart);
        } catch (Throwable ignored) {
            in.readerIndex(payloadStart);
        }
        byte[] rest = new byte[in.readableBytes()];
        in.readBytes(rest);
        return new RawPacket(id, flow, rest);
    }

    public static Packet<?> decode(PacketFlow flow, byte[] raw) {
        ByteBuf buf = Unpooled.wrappedBuffer(raw);
        try {
            return decode(flow, buf);
        } finally {
            buf.release();
        }
    }
}
