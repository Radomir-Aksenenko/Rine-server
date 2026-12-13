package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.PathfinderMob;

import java.util.EnumSet;
import java.util.function.Predicate;

public class TemptGoal extends Goal {
    protected final PathfinderMob mob;
    private final double speedModifier;

    public TemptGoal(PathfinderMob mob, double speedModifier, Predicate<?> items, boolean canScare) {
        this.mob = mob;
        this.speedModifier = speedModifier;
        setFlags(EnumSet.of(Flag.MOVE, Flag.LOOK));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "tempt"; }
    @Override public Double rineSpeedMod() { return speedModifier; }
}
