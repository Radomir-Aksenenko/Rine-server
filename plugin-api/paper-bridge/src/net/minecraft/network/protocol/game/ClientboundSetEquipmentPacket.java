package net.minecraft.network.protocol.game;

import com.mojang.datafixers.util.Pair;
import net.minecraft.core.RegistryAccess;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.item.ItemStack;

import java.util.List;

/** Protocol 777 `ClientboundSetEquipmentPacket` (`C_SET_EQUIPMENT = 104`). */
public class ClientboundSetEquipmentPacket implements Packet<Object> {
    private static final int CONTINUE_MASK = -128;
    private final int entity;
    private final List<Pair<EquipmentSlot, ItemStack>> slots;

    public ClientboundSetEquipmentPacket(int entity, List<Pair<EquipmentSlot, ItemStack>> slots) {
        this.entity = entity;
        this.slots = slots == null ? List.of() : List.copyOf(slots);
    }

    public int getEntity() { return entity; }
    public List<Pair<EquipmentSlot, ItemStack>> getSlots() { return slots; }

    @Override
    public int packetId() {
        return PacketIds.C_SET_EQUIPMENT;
    }

    @Override
    public void write(FriendlyByteBuf buf) {
        RegistryFriendlyByteBuf rbuf = buf instanceof RegistryFriendlyByteBuf r
            ? r
            : new RegistryFriendlyByteBuf(buf.unwrap(), RegistryAccess.EMPTY);
        rbuf.writeVarInt(entity);
        int size = slots.size();
        for (int i = 0; i < size; i++) {
            Pair<EquipmentSlot, ItemStack> e = slots.get(i);
            int slotId = e.getFirst().ordinal();
            boolean more = i < size - 1;
            rbuf.writeByte(more ? (slotId | CONTINUE_MASK) : slotId);
            ItemStack.OPTIONAL_STREAM_CODEC.encode(rbuf, e.getSecond());
        }
    }
}
