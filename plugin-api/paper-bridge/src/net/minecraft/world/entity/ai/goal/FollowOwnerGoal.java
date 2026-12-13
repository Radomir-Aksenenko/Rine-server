package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.TamableAnimal;

import java.util.EnumSet;

public class FollowOwnerGoal extends Goal {
    private final TamableAnimal tamable;
    private final double speedModifier;

    public FollowOwnerGoal(TamableAnimal tamable, double speedModifier, float startDistance, float stopDistance) {
        this.tamable = tamable;
        this.speedModifier = speedModifier;
        setFlags(EnumSet.of(Flag.MOVE, Flag.LOOK));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "follow_owner"; }
    @Override public Double rineSpeedMod() { return speedModifier; }
}
