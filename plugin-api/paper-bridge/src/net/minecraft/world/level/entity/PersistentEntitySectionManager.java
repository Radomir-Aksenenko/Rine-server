package net.minecraft.world.level.entity;

import net.minecraft.world.entity.Entity;
import net.minecraft.world.phys.AABB;

import java.util.Map;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.Consumer;
import java.util.function.Function;

/** Vanilla 26.3 `net.minecraft.world.level.entity.PersistentEntitySectionManager`. */
public class PersistentEntitySectionManager<T extends EntityAccess> {
    private final Map<Integer, T> byId = new ConcurrentHashMap<>();
    private final Map<UUID, T> byUuid = new ConcurrentHashMap<>();
    private final Function<T, Boolean> onAdd;
    private final LevelEntityGetter<T> entityGetter = new LevelEntityGetter<>() {
        @Override public T get(int id) { return byId.get(id); }
        @Override public T get(UUID uuid) { return byUuid.get(uuid); }
        @Override public Iterable<T> getAll() { return byId.values(); }
        @Override public void get(AABB box, Consumer<T> output) {
            for (T e : byId.values()) {
                if (e.getBoundingBox().intersects(box)) output.accept(e);
            }
        }
    };

    public PersistentEntitySectionManager() {
        this(null);
    }

    public PersistentEntitySectionManager(Function<T, Boolean> onAdd) {
        this.onAdd = onAdd;
    }

    public boolean addNewEntity(T entity) {
        if (entity == null) return false;
        byId.put(entity.getId(), entity);
        if (entity.getUUID() != null) {
            byUuid.put(entity.getUUID(), entity);
        }
        if (entity instanceof Entity e) {
            e.valid = true;
        }
        if (onAdd != null) {
            return Boolean.TRUE.equals(onAdd.apply(entity));
        }
        return true;
    }

    public void removeEntity(T entity) {
        if (entity == null) return;
        byId.remove(entity.getId());
        if (entity.getUUID() != null) {
            byUuid.remove(entity.getUUID());
        }
        if (entity instanceof Entity e) {
            e.valid = false;
        }
    }

    public void clear() {
        for (T entity : byId.values()) {
            if (entity instanceof Entity e) {
                e.valid = false;
            }
        }
        byId.clear();
        byUuid.clear();
    }

    public LevelEntityGetter<T> getEntityGetter() {
        return entityGetter;
    }
}
