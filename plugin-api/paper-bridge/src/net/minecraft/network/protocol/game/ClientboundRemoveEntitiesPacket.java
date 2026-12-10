package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;

/** Protocol 777 `ClientboundRemoveEntitiesPacket` (`C_REMOVE_ENTITIES = 78`). */
public class ClientboundRemoveEntitiesPacket implements Packet<Object> {
    private final int[] entityIds;

    public ClientboundRemoveEntitiesPacket(int... entityIds) {
        this.entityIds = entityIds != null ? entityIds : new int[0];
    }

    @Override public int packetId() { return PacketIds.C_REMOVE_ENTITIES; }
    public int[] getEntityIds() { return entityIds; }

    @Override
    public void write(FriendlyByteBuf buf) {
        buf.writeVarInt(entityIds.length);
        for (int id : entityIds) {
            buf.writeVarInt(id);
        }
    }
}
