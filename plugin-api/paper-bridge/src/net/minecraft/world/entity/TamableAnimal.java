package net.minecraft.world.entity;

import net.minecraft.world.entity.animal.Animal;
import net.minecraft.world.level.Level;

import java.util.UUID;

/** Vanilla 26.3 `net.minecraft.world.entity.TamableAnimal`. */
public class TamableAnimal extends Animal {
    private boolean tame;
    private boolean orderedToSit;
    private UUID ownerUuid;

    public TamableAnimal(EntityType<? extends TamableAnimal> type, Level level) {
        super(type, level);
    }

    public boolean isTame() { return tame; }
    public void setTame(boolean tame, boolean applyTamingSideEffects) { this.tame = tame; }
    public boolean isOrderedToSit() { return orderedToSit; }
    public void setOrderedToSit(boolean orderedToSit) { this.orderedToSit = orderedToSit; }
    public UUID getOwnerUUID() { return ownerUuid; }
    public void setOwnerUUID(UUID ownerUuid) { this.ownerUuid = ownerUuid; }
}
