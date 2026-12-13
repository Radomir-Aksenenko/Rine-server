package net.minecraft.network.protocol.game;

import net.minecraft.core.RegistryAccess;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.syncher.SynchedEntityData;

import java.util.ArrayList;
import java.util.List;

/** Protocol 777 `ClientboundSetEntityDataPacket` (`C_SET_ENTITY_DATA = 101`). */
public record ClientboundSetEntityDataPacket(int id, List<SynchedEntityData.DataValue<?>> packedItems) implements Packet<Object> {
    public static final int EOF_MARKER = 255;

    public ClientboundSetEntityDataPacket {
        packedItems = packedItems == null ? List.of() : List.copyOf(packedItems);
    }

    public static ClientboundSetEntityDataPacket decode(RegistryFriendlyByteBuf input) {
        int entityId = input.readVarInt();
        List<SynchedEntityData.DataValue<?>> items = new ArrayList<>();
        int idx;
        while ((idx = input.readUnsignedByte()) != EOF_MARKER) {
            items.add(SynchedEntityData.DataValue.read(input, idx));
        }
        return new ClientboundSetEntityDataPacket(entityId, items);
    }

    @Override
    public int packetId() {
        return PacketIds.C_SET_ENTITY_DATA;
    }

    @Override
    public void write(FriendlyByteBuf buf) {
        RegistryFriendlyByteBuf rbuf = buf instanceof RegistryFriendlyByteBuf r
            ? r
            : new RegistryFriendlyByteBuf(buf.unwrap(), RegistryAccess.EMPTY);
        rbuf.writeVarInt(id);
        for (SynchedEntityData.DataValue<?> item : packedItems) {
            item.write(rbuf);
        }
        rbuf.writeByte(EOF_MARKER);
    }
}
