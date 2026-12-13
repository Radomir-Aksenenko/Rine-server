package net.minecraft.world.level.block.state.properties;

import java.util.Arrays;
import java.util.Collection;
import java.util.List;
import java.util.Locale;

/** Vanilla 26.3 `net.minecraft.world.level.block.state.properties.EnumProperty`. */
public class EnumProperty<T extends Enum<T>> extends Property<T> {
    private final List<T> values;

    protected EnumProperty(String name, Class<T> clazz, Collection<T> values) {
        super(name, clazz);
        this.values = List.copyOf(values);
    }

    public static <T extends Enum<T>> EnumProperty<T> create(String name, Class<T> clazz) {
        return new EnumProperty<>(name, clazz, Arrays.asList(clazz.getEnumConstants()));
    }

    @SafeVarargs
    public static <T extends Enum<T>> EnumProperty<T> create(String name, Class<T> clazz, T... values) {
        return new EnumProperty<>(name, clazz, Arrays.asList(values));
    }

    @Override
    public Collection<T> getPossibleValues() {
        return values;
    }

    @Override
    public String getName(T value) {
        return value.name().toLowerCase(Locale.ROOT);
    }
}
