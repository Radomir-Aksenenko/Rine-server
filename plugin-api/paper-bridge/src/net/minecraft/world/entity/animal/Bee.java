package net.minecraft.world.entity.animal;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.NeutralMob;
import net.minecraft.world.level.Level;

import java.util.UUID;

public class Bee extends Animal implements NeutralMob {
    private int angerTime;
    private UUID angerTarget;

    public Bee(EntityType<? extends Bee> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Bee(Level level) { super((EntityType<? extends Animal>) (EntityType<?>) EntityTypes.byKey("minecraft:bee"), level); }

    @Override public int getRemainingPersistentAngerTime() { return angerTime; }
    @Override public void setRemainingPersistentAngerTime(int t) { angerTime = t; }
    @Override public UUID getPersistentAngerTarget() { return angerTarget; }
    @Override public void setPersistentAngerTarget(UUID target) { angerTarget = target; }
    @Override public void startPersistentAngerTimer() { angerTime = 400; }
}
