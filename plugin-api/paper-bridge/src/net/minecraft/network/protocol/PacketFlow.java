package net.minecraft.network.protocol;

/** Vanilla `net.minecraft.network.protocol.PacketFlow`. */
public enum PacketFlow {
    SERVERBOUND("serverbound"),
    CLIENTBOUND("clientbound");

    private final String id;
    PacketFlow(String id) { this.id = id; }
    public String id() { return id; }
    public PacketFlow getOpposite() { return this == CLIENTBOUND ? SERVERBOUND : CLIENTBOUND; }
}
