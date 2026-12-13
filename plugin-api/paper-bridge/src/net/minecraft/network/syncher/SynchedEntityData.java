package net.minecraft.network.syncher;

import net.minecraft.network.RegistryFriendlyByteBuf;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.concurrent.ConcurrentHashMap;

/** Vanilla 26.3 `net.minecraft.network.syncher.SynchedEntityData`. */
public class SynchedEntityData {
    private static final Map<Class<?>, Integer> CLASS_NEXT_ID = new ConcurrentHashMap<>();

    private final Map<Integer, DataItem<?>> itemsById = new ConcurrentHashMap<>();
    private boolean isDirty = false;

    public SynchedEntityData() {}

    public static <T> EntityDataAccessor<T> defineId(Class<?> clazz, EntityDataSerializer<T> serializer) {
        int id = CLASS_NEXT_ID.compute(clazz, (c, prev) -> prev == null ? nextBaseId(c) : prev + 1);
        return serializer.createAccessor(id);
    }

    private static int nextBaseId(Class<?> clazz) {
        for (Class<?> sup = clazz.getSuperclass(); sup != null; sup = sup.getSuperclass()) {
            Integer prev = CLASS_NEXT_ID.get(sup);
            if (prev != null) {
                return prev + 1;
            }
        }
        return 0;
    }

    public <T> void define(EntityDataAccessor<T> accessor, T initialValue) {
        itemsById.put(accessor.id(), new DataItem<>(accessor, initialValue));
    }

    @SuppressWarnings("unchecked")
    public <T> T get(EntityDataAccessor<T> accessor) {
        DataItem<?> item = itemsById.get(accessor.id());
        if (item != null) {
            return (T) item.getValue();
        }
        return defaultFor(accessor);
    }

    public <T> void set(EntityDataAccessor<T> accessor, T value) {
        set(accessor, value, false);
    }

    @SuppressWarnings("unchecked")
    public <T> void set(EntityDataAccessor<T> accessor, T value, boolean force) {
        DataItem<T> item = (DataItem<T>) itemsById.get(accessor.id());
        if (item == null) {
            item = new DataItem<>(accessor, value);
            item.setDirty(true);
            itemsById.put(accessor.id(), item);
            this.isDirty = true;
            return;
        }
        if (force || !Objects.equals(value, item.getValue())) {
            item.setValue(value);
            item.setDirty(true);
            this.isDirty = true;
        }
    }

    public boolean isDirty() {
        return isDirty;
    }

    public List<DataValue<?>> packDirty() {
        if (!isDirty) return List.of();
        List<DataValue<?>> list = new ArrayList<>();
        for (DataItem<?> item : itemsById.values()) {
            if (item.isDirty()) {
                item.setDirty(false);
                list.add(item.value());
            }
        }
        this.isDirty = false;
        return list;
    }

    public List<DataValue<?>> getNonDefaultValues() {
        List<DataValue<?>> list = new ArrayList<>();
        for (DataItem<?> item : itemsById.values()) {
            if (!item.isSetToDefault()) {
                list.add(item.value());
            }
        }
        return list;
    }

    public List<DataValue<?>> packAll() {
        List<DataValue<?>> list = new ArrayList<>(itemsById.size());
        for (DataItem<?> item : itemsById.values()) {
            list.add(item.value());
        }
        return list;
    }

    @SuppressWarnings("unchecked")
    private static <T> T defaultFor(EntityDataAccessor<T> accessor) {
        if (accessor.serializer() == EntityDataSerializers.BYTE) return (T) Byte.valueOf((byte) 0);
        if (accessor.serializer() == EntityDataSerializers.INT) return (T) Integer.valueOf(0);
        if (accessor.serializer() == EntityDataSerializers.FLOAT) return (T) Float.valueOf(0.0f);
        if (accessor.serializer() == EntityDataSerializers.BOOLEAN) return (T) Boolean.FALSE;
        if (accessor.serializer() == EntityDataSerializers.OPTIONAL_UNSIGNED_INT) return (T) java.util.OptionalInt.empty();
        if (accessor.serializer() == EntityDataSerializers.OPTIONAL_BLOCK_POS) return (T) java.util.Optional.empty();
        if (accessor.serializer() == EntityDataSerializers.OPTIONAL_COMPONENT) return (T) java.util.Optional.empty();
        if (accessor.serializer() == EntityDataSerializers.POSE) return (T) net.minecraft.world.entity.Pose.STANDING;
        if (accessor.serializer() == EntityDataSerializers.HUMANOID_ARM) return (T) net.minecraft.world.entity.HumanoidArm.RIGHT;
        if (accessor.serializer() == EntityDataSerializers.PARTICLE) {
            return (T) net.minecraft.core.particles.ColorParticleOption.create(
                net.minecraft.core.particles.ParticleTypes.ENTITY_EFFECT, -1);
        }
        return null;
    }

    public static class DataItem<T> {
        private final EntityDataAccessor<T> accessor;
        private T value;
        private final T initialValue;
        private boolean dirty;

        public DataItem(EntityDataAccessor<T> accessor, T initialValue) {
            this.accessor = accessor;
            this.initialValue = initialValue;
            this.value = initialValue;
        }

        public EntityDataAccessor<T> getAccessor() { return accessor; }
        public T getValue() { return value; }
        public void setValue(T value) { this.value = value; }
        public boolean isDirty() { return dirty; }
        public void setDirty(boolean dirty) { this.dirty = dirty; }
        public boolean isSetToDefault() { return Objects.equals(initialValue, value); }
        public DataValue<T> value() { return DataValue.create(accessor, value); }
    }

    public record DataValue<T>(int id, EntityDataSerializer<T> serializer, T value) {
        public static <T> DataValue<T> create(EntityDataAccessor<T> accessor, T value) {
            EntityDataSerializer<T> serializer = accessor.serializer();
            return new DataValue<>(accessor.id(), serializer, serializer.copy(value));
        }

        @SuppressWarnings("unchecked")
        public void write(RegistryFriendlyByteBuf output) {
            int serializerId = EntityDataSerializers.getSerializedId(this.serializer);
            if (serializerId < 0) {
                throw new IllegalArgumentException("Unknown serializer type " + this.serializer);
            }
            output.writeByte(this.id);
            output.writeVarInt(serializerId);
            ((EntityDataSerializer<T>) this.serializer).codec().encode(output, this.value);
        }

        public static DataValue<?> read(RegistryFriendlyByteBuf input, int id) {
            int type = input.readVarInt();
            EntityDataSerializer<?> serializer = EntityDataSerializers.getSerializer(type);
            if (serializer == null) {
                throw new IllegalArgumentException("Unknown serializer type " + type);
            }
            return read(input, id, serializer);
        }

        private static <T> DataValue<T> read(RegistryFriendlyByteBuf input, int id, EntityDataSerializer<T> serializer) {
            return new DataValue<>(id, serializer, serializer.codec().decode(input));
        }
    }
}
