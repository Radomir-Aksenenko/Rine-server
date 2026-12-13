package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.NeutralMob;
import net.minecraft.world.level.Level;

import java.util.UUID;

public class EnderMan extends Monster implements NeutralMob {
    private int angerTime;
    private UUID angerTarget;

    public EnderMan(EntityType<? extends EnderMan> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public EnderMan(Level level) { super((EntityType<? extends Monster>) (EntityType<?>) EntityTypes.byKey("minecraft:enderman"), level); }

    @Override public int getRemainingPersistentAngerTime() { return angerTime; }
    @Override public void setRemainingPersistentAngerTime(int t) { angerTime = t; }
    @Override public UUID getPersistentAngerTarget() { return angerTarget; }
    @Override public void setPersistentAngerTarget(UUID target) { angerTarget = target; }
    @Override public void startPersistentAngerTimer() { angerTime = 400; }
}
