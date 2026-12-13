package net.minecraft.world.level.block.state;

import net.minecraft.world.level.block.state.properties.Property;

/** Vanilla 26.3 `net.minecraft.world.level.block.state.StateHolder` (preserves erased `(Property, Comparable)Object` return on `setValue`). */
public abstract class StateHolder<O, S> {
    protected final O owner;

    protected StateHolder(O owner) {
        this.owner = owner;
    }

    public abstract <T extends Comparable<T>, V extends T> S setValue(Property<T> property, V value);
}
