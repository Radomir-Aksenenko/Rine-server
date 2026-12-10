package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;

import java.util.List;
import java.util.UUID;

/** Protocol 777 `ClientboundPlayerInfoRemovePacket` (`C_PLAYER_INFO_REMOVE = 70`). */
public class ClientboundPlayerInfoRemovePacket implements Packet<Object> {
    private final List<UUID> profileIds;

    public ClientboundPlayerInfoRemovePacket(List<UUID> profileIds) {
        this.profileIds = List.copyOf(profileIds);
    }

    @Override public int packetId() { return PacketIds.C_PLAYER_INFO_REMOVE; }
    public List<UUID> profileIds() { return profileIds; }

    @Override
    public void write(FriendlyByteBuf buf) {
        buf.writeVarInt(profileIds.size());
        for (UUID id : profileIds) buf.writeUUID(id);
    }
}
