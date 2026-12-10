package net.minecraft.network.protocol.game;

import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import net.minecraft.core.BlockPos;
import net.minecraft.network.FriendlyByteBuf;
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
            if (flow == PacketFlow.SERVERBOUND) {
                switch (id) {
                    case PacketIds.S_ACCEPT_TELEPORTATION -> {
                        return new CorePlayPackets.ServerboundAcceptTeleportationPacket(fbuf.readVarInt());
                    }
                    case PacketIds.S_CHAT_COMMAND -> {
                        return new CorePlayPackets.ServerboundChatCommandPacket(fbuf.readUtf());
                    }
                    case PacketIds.S_CUSTOM_PAYLOAD -> {
                        String ch = fbuf.readUtf();
                        byte[] rest = new byte[in.readableBytes()];
                        in.readBytes(rest);
                        return new CorePlayPackets.CustomPayloadPacket(flow, ch, rest);
                    }
                    case PacketIds.S_KEEP_ALIVE -> {
                        return new CorePlayPackets.ServerboundKeepAlivePacket(fbuf.readLong());
                    }
                    case PacketIds.S_MOVE_PLAYER_POS,
                         PacketIds.S_MOVE_PLAYER_POS_ROT,
                         PacketIds.S_MOVE_PLAYER_ROT,
                         PacketIds.S_MOVE_PLAYER_STATUS_ONLY -> {
                        return ServerboundMovePlayerPacket.decode(id, fbuf);
                    }
                    case PacketIds.S_SET_CARRIED_ITEM -> {
                        return new CorePlayPackets.ServerboundSetCarriedItemPacket(fbuf.readShort());
                    }
                    default -> {}
                }
            } else {
                switch (id) {
                    case PacketIds.C_BLOCK_UPDATE -> {
                        BlockPos pos = fbuf.readBlockPos();
                        BlockState st = BlockState.byId(fbuf.readVarInt());
                        return new ClientboundBlockUpdatePacket(pos, st);
                    }
                    case PacketIds.C_CUSTOM_PAYLOAD -> {
                        String ch = fbuf.readUtf();
                        byte[] rest = new byte[in.readableBytes()];
                        in.readBytes(rest);
                        return new CorePlayPackets.CustomPayloadPacket(flow, ch, rest);
                    }
                    case PacketIds.C_KEEP_ALIVE -> {
                        return new CorePlayPackets.ClientboundKeepAlivePacket(fbuf.readLong());
                    }
                    case PacketIds.C_REMOVE_ENTITIES -> {
                        int count = fbuf.readVarInt();
                        int[] ids = new int[count];
                        for (int i = 0; i < count; i++) ids[i] = fbuf.readVarInt();
                        return new ClientboundRemoveEntitiesPacket(ids);
                    }
                    case PacketIds.C_ROTATE_HEAD -> {
                        return new ClientboundRotateHeadPacket(fbuf.readVarInt(), fbuf.readByte());
                    }
                    case PacketIds.C_SET_ENTITY_MOTION -> {
                        return new CorePlayPackets.ClientboundSetEntityMotionPacket(
                            fbuf.readVarInt(), fbuf.readShort(), fbuf.readShort(), fbuf.readShort()
                        );
                    }
                    case PacketIds.C_SET_HEALTH -> {
                        return new CorePlayPackets.ClientboundSetHealthPacket(
                            fbuf.readFloat(), fbuf.readVarInt(), fbuf.readFloat()
                        );
                    }
                    case PacketIds.C_SET_TIME -> {
                        return new CorePlayPackets.ClientboundSetTimePacket(
                            fbuf.readLong(), fbuf.readLong(), fbuf.readBoolean()
                        );
                    }
                    default -> {}
                }
            }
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
