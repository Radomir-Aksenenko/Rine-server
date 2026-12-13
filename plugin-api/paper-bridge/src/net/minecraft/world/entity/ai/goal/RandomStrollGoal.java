package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.PathfinderMob;

import java.util.EnumSet;

public class RandomStrollGoal extends Goal {
    protected final PathfinderMob mob;
    protected final double speedModifier;
    protected int interval;

    public RandomStrollGoal(PathfinderMob mob, double speedModifier) {
        this(mob, speedModifier, 120);
    }

    public RandomStrollGoal(PathfinderMob mob, double speedModifier, int interval) {
        this.mob = mob;
        this.speedModifier = speedModifier;
        this.interval = interval;
        setFlags(EnumSet.of(Flag.MOVE));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "random_stroll"; }
    @Override public Double rineSpeedMod() { return speedModifier; }
}
