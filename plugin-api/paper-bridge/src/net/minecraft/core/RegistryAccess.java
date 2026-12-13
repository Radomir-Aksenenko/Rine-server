package net.minecraft.core;

/** Vanilla 26.3 `net.minecraft.core.RegistryAccess`. */
public interface RegistryAccess {
    interface Frozen extends RegistryAccess {}

    Frozen EMPTY = new Frozen() {};

    default Frozen freeze() {
        return EMPTY;
    }
}
