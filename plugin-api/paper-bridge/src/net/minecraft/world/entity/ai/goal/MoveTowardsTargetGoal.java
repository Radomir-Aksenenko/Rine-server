package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.PathfinderMob;

import java.util.EnumSet;

public class MoveTowardsTargetGoal extends Goal {
    private final PathfinderMob mob;
    private final double speedModifier;

    public MoveTowardsTargetGoal(PathfinderMob mob, double speedModifier, float within) {
        this.mob = mob;
        this.speedModifier = speedModifier;
        setFlags(EnumSet.of(Flag.MOVE));
    }

    @Override public boolean canUse() { return false; }
    @Override public Double rineSpeedMod() { return speedModifier; }
}
