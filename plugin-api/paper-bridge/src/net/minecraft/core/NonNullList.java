package net.minecraft.core;

import java.util.AbstractList;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Objects;

/** Vanilla 26.3 `net.minecraft.core.NonNullList`. */
public class NonNullList<E> extends AbstractList<E> {
    private final List<E> list;
    private final E defaultValue;

    protected NonNullList(List<E> delegate, E defaultValue) {
        this.list = delegate;
        this.defaultValue = defaultValue;
    }

    public static <E> NonNullList<E> create() {
        return new NonNullList<>(new ArrayList<>(), null);
    }

    public static <E> NonNullList<E> createWithCapacity(int initialCapacity) {
        return new NonNullList<>(new ArrayList<>(initialCapacity), null);
    }

    public static <E> NonNullList<E> withSize(int size, E defaultValue) {
        Objects.requireNonNull(defaultValue);
        Object[] objects = new Object[size];
        Arrays.fill(objects, defaultValue);
        @SuppressWarnings("unchecked")
        List<E> list = (List<E>) (List<?>) new ArrayList<>(Arrays.asList(objects));
        return new NonNullList<>(list, defaultValue);
    }

    @SafeVarargs
    public static <E> NonNullList<E> of(E defaultValue, E... elements) {
        Objects.requireNonNull(defaultValue);
        List<E> list = new ArrayList<>(elements.length);
        for (E element : elements) {
            Objects.requireNonNull(element);
            list.add(element);
        }
        return new NonNullList<>(list, defaultValue);
    }

    @Override
    public E get(int index) {
        return list.get(index);
    }

    @Override
    public E set(int index, E element) {
        Objects.requireNonNull(element);
        return list.set(index, element);
    }

    @Override
    public void add(int index, E element) {
        Objects.requireNonNull(element);
        list.add(index, element);
    }

    @Override
    public E remove(int index) {
        return list.remove(index);
    }

    @Override
    public int size() {
        return list.size();
    }

    @Override
    public void clear() {
        if (defaultValue == null) {
            list.clear();
        } else {
            for (int i = 0; i < size(); i++) {
                set(i, defaultValue);
            }
        }
    }
}
