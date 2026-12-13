package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.world.entity.Entity;

import java.util.List;

/** Protocol 777 `ClientboundSetPassengersPacket` (`C_SET_PASSENGERS = 109`). */
public class ClientboundSetPassengersPacket implements Packet<Object> {
    private final int vehicle;
    private final int[] passengers;

    public ClientboundSetPassengersPacket(Entity vehicle) {
        this.vehicle = vehicle.getId();
        List<Entity> list = vehicle.getPassengers();
        this.passengers = new int[list.size()];
        for (int i = 0; i < list.size(); i++) {
            this.passengers[i] = list.get(i).getId();
        }
    }

    public ClientboundSetPassengersPacket(int vehicle, int[] passengers) {
        this.vehicle = vehicle;
        this.passengers = passengers == null ? new int[0] : passengers;
    }

    public int getVehicle() { return vehicle; }
    public int[] getPassengers() { return passengers; }

    @Override
    public int packetId() {
        return PacketIds.C_SET_PASSENGERS;
    }

    @Override
    public void write(FriendlyByteBuf buf) {
        buf.writeVarInt(vehicle);
        buf.writeVarIntArray(passengers);
    }
}
