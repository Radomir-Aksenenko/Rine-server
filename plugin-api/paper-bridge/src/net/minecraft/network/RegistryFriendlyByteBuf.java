package net.minecraft.network;

import io.netty.buffer.ByteBuf;

/** Vanilla 26.3 `net.minecraft.network.RegistryFriendlyByteBuf`. */
public class RegistryFriendlyByteBuf extends FriendlyByteBuf {
    public RegistryFriendlyByteBuf(ByteBuf source) {
        super(source);
    }
}
