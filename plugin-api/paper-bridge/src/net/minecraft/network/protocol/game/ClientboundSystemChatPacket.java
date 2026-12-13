package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.chat.Component;
import net.minecraft.network.protocol.Packet;

/** Protocol 777 `ClientboundSystemChatPacket` (`C_SYSTEM_CHAT = 124`). */
public record ClientboundSystemChatPacket(Component content, boolean overlay) implements Packet<Object> {
    public ClientboundSystemChatPacket(net.kyori.adventure.text.Component content, boolean overlay) {
        this(Component.fromAdventure(content), overlay);
    }

    public static ClientboundSystemChatPacket decode(FriendlyByteBuf input) {
        Component comp = Component.fromNbt(input.readNetworkNbt());
        boolean overlay = input.readBoolean();
        return new ClientboundSystemChatPacket(comp, overlay);
    }

    @Override
    public int packetId() {
        return PacketIds.C_SYSTEM_CHAT;
    }

    @Override
    public void write(FriendlyByteBuf buf) {
        buf.writeNetworkNbt(content != null ? content.toNbt() : Component.empty().toNbt());
        buf.writeBoolean(overlay);
    }
}
