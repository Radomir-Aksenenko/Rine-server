package net.minecraft.network.protocol.game;

import net.minecraft.core.BlockPos;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.world.level.block.state.BlockState;

/** Protocol 777 `ClientboundBlockUpdatePacket` (`C_BLOCK_UPDATE = 8`). */
public class ClientboundBlockUpdatePacket implements Packet<Object> {
    private final BlockPos pos;
    private final BlockState blockState;

    public ClientboundBlockUpdatePacket(BlockPos pos, BlockState state) {
        this.pos = pos.immutable();
        this.blockState = state;
    }

    @Override public int packetId() { return PacketIds.C_BLOCK_UPDATE; }
    public BlockPos getPos() { return pos; }
    public BlockState getBlockState() { return blockState; }

    @Override
    public void write(FriendlyByteBuf buf) {
        buf.writeBlockPos(pos);
        buf.writeVarInt(blockState.getStateId());
    }
}
