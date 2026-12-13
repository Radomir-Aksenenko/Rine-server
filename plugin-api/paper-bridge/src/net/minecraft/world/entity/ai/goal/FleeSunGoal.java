package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.PathfinderMob;

import java.util.EnumSet;

public class FleeSunGoal extends Goal {
    protected final PathfinderMob mob;
    private final double speedModifier;

    public FleeSunGoal(PathfinderMob mob, double speedModifier) {
        this.mob = mob;
        this.speedModifier = speedModifier;
        setFlags(EnumSet.of(Flag.MOVE));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "flee_sun"; }
    @Override public Double rineSpeedMod() { return speedModifier; }
}
