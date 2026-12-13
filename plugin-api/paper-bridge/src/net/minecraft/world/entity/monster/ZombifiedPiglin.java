package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.NeutralMob;
import net.minecraft.world.level.Level;

import java.util.UUID;

public class ZombifiedPiglin extends Zombie implements NeutralMob {
    private int angerTime;
    private UUID angerTarget;

    public ZombifiedPiglin(EntityType<? extends ZombifiedPiglin> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public ZombifiedPiglin(Level level) { super((EntityType<? extends Zombie>) (EntityType<?>) EntityTypes.byKey("minecraft:zombified_piglin"), level); }

    @Override public int getRemainingPersistentAngerTime() { return angerTime; }
    @Override public void setRemainingPersistentAngerTime(int t) { angerTime = t; }
    @Override public UUID getPersistentAngerTarget() { return angerTarget; }
    @Override public void setPersistentAngerTarget(UUID target) { angerTarget = target; }
    @Override public void startPersistentAngerTimer() { angerTime = 400; }
}
