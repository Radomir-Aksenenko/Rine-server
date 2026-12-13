package net.minecraft.network.syncher;

/** Vanilla 26.3 `net.minecraft.network.syncher.EntityDataAccessor`. */
public record EntityDataAccessor<T>(int id, EntityDataSerializer<T> serializer) {
    @Override
    public boolean equals(Object o) {
        if (this == o) return true;
        if (o != null && getClass() == o.getClass()) {
            return id == ((EntityDataAccessor<?>) o).id;
        }
        return false;
    }

    @Override
    public int hashCode() {
        return id;
    }
}
