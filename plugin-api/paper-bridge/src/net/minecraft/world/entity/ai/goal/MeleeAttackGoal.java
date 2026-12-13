package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.PathfinderMob;

import java.util.EnumSet;

public class MeleeAttackGoal extends Goal {
    protected final PathfinderMob mob;
    private final double speedModifier;
    private final boolean followingTargetEvenIfNotSeen;

    public MeleeAttackGoal(PathfinderMob mob, double speedModifier, boolean followingTargetEvenIfNotSeen) {
        this.mob = mob;
        this.speedModifier = speedModifier;
        this.followingTargetEvenIfNotSeen = followingTargetEvenIfNotSeen;
        setFlags(EnumSet.of(Flag.MOVE, Flag.LOOK));
    }

    @Override public boolean canUse() { return mob.getTarget() != null; }
    @Override public String rineGoalKey() { return "melee_attack"; }
    @Override public Double rineSpeedMod() { return speedModifier; }
}
