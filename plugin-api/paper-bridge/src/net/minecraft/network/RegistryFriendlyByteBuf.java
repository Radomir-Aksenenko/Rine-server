package net.minecraft.network;

import io.netty.buffer.ByteBuf;
import net.minecraft.core.RegistryAccess;

/** Vanilla 26.3 `net.minecraft.network.RegistryFriendlyByteBuf`. */
public class RegistryFriendlyByteBuf extends FriendlyByteBuf {
    private final RegistryAccess registryAccess;

    public RegistryFriendlyByteBuf(ByteBuf source) {
        this(source, RegistryAccess.EMPTY);
    }

    public RegistryFriendlyByteBuf(ByteBuf source, RegistryAccess registryAccess) {
        super(source);
        this.registryAccess = registryAccess != null ? registryAccess : RegistryAccess.EMPTY;
    }

    public RegistryAccess registryAccess() {
        return registryAccess;
    }
}
