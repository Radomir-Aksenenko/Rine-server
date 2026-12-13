package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;

import java.util.ArrayList;
import java.util.List;

/** Protocol 777 `ClientboundBundlePacket`. */
public class ClientboundBundlePacket implements Packet<Object> {
    private final Iterable<Packet<?>> packets;

    @SuppressWarnings("unchecked")
    public ClientboundBundlePacket(Iterable<? extends Packet<?>> packets) {
        if (packets == null) {
            this.packets = List.of();
        } else {
            List<Packet<?>> copy = new ArrayList<>();
            for (Packet<?> p : packets) {
                if (p != null) copy.add(p);
            }
            this.packets = copy;
        }
    }

    public Iterable<Packet<?>> subPackets() {
        return packets;
    }

    @Override
    public int packetId() {
        return PacketIds.C_BUNDLE_DELIMITER;
    }

    @Override
    public void write(FriendlyByteBuf buf) {
    }
}
