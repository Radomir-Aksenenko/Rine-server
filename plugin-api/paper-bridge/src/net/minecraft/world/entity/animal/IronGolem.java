package net.minecraft.world.entity.animal;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.NeutralMob;
import net.minecraft.world.entity.PathfinderMob;
import net.minecraft.world.entity.ai.goal.*;
import net.minecraft.world.entity.ai.goal.target.HurtByTargetGoal;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.level.Level;

import java.util.UUID;

public class IronGolem extends PathfinderMob implements NeutralMob {
    private int angerTime;
    private UUID angerTarget;

    public IronGolem(EntityType<? extends IronGolem> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public IronGolem(Level level) { super((EntityType<? extends PathfinderMob>) (EntityType<?>) EntityTypes.byKey("minecraft:iron_golem"), level); }

    @Override
    protected void registerGoals() {
        goalSelector.addGoal(1, new MeleeAttackGoal(this, 1.0, true));
        goalSelector.addGoal(2, new MoveTowardsTargetGoal(this, 0.9, 32.0f));
        goalSelector.addGoal(5, new OfferFlowerGoal(this));
        goalSelector.addGoal(7, new LookAtPlayerGoal(this, Player.class, 6.0f));
        goalSelector.addGoal(8, new RandomLookAroundGoal(this));
        targetSelector.addGoal(2, new HurtByTargetGoal(this));
    }

    @Override public int getRemainingPersistentAngerTime() { return angerTime; }
    @Override public void setRemainingPersistentAngerTime(int t) { angerTime = t; }
    @Override public UUID getPersistentAngerTarget() { return angerTarget; }
    @Override public void setPersistentAngerTarget(UUID target) { angerTarget = target; }
    @Override public void startPersistentAngerTimer() { angerTime = 400; }
}
