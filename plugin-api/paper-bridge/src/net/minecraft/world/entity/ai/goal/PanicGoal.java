package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.PathfinderMob;

import java.util.EnumSet;

public class PanicGoal extends Goal {
    protected final PathfinderMob mob;
    protected final double speedModifier;

    public PanicGoal(PathfinderMob mob, double speedModifier) {
        this.mob = mob;
        this.speedModifier = speedModifier;
        setFlags(EnumSet.of(Flag.MOVE));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "panic"; }
    @Override public Double rineSpeedMod() { return speedModifier; }
}
