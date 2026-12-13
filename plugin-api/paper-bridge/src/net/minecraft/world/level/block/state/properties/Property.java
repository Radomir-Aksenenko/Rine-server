package net.minecraft.world.level.block.state.properties;

import java.util.Collection;

/** Vanilla 26.3 `net.minecraft.world.level.block.state.properties.Property`. */
public abstract class Property<T extends Comparable<T>> {
    private final Class<T> clazz;
    private final String name;

    protected Property(String name, Class<T> clazz) {
        this.name = name;
        this.clazz = clazz;
    }

    public String getName() { return name; }
    public Class<T> getValueClass() { return clazz; }
    public abstract Collection<T> getPossibleValues();
    public abstract String getName(T value);

    @Override
    public String toString() {
        return clazz.getSimpleName() + "{name=" + name + "}";
    }
}
