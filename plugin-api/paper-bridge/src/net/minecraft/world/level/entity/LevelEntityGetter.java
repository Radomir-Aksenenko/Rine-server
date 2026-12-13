package net.minecraft.world.level.entity;

import net.minecraft.world.phys.AABB;

import java.util.UUID;
import java.util.function.Consumer;

/** Vanilla 26.3 `net.minecraft.world.level.entity.LevelEntityGetter`. */
public interface LevelEntityGetter<T extends EntityAccess> {
    T get(int id);
    T get(UUID uuid);
    Iterable<T> getAll();
    void get(AABB boundingBox, Consumer<T> output);
}
