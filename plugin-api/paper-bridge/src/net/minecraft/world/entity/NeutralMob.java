package net.minecraft.world.entity;

import java.util.UUID;

/** Vanilla 26.3 `net.minecraft.world.entity.NeutralMob`. */
public interface NeutralMob {
    int getRemainingPersistentAngerTime();
    void setRemainingPersistentAngerTime(int remainingPersistentAngerTime);
    UUID getPersistentAngerTarget();
    void setPersistentAngerTarget(UUID target);
    void startPersistentAngerTimer();
}
