package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.PathfinderMob;

public class WaterAvoidingRandomStrollGoal extends RandomStrollGoal {
    public WaterAvoidingRandomStrollGoal(PathfinderMob mob, double speedModifier) {
        super(mob, speedModifier);
    }

    public WaterAvoidingRandomStrollGoal(PathfinderMob mob, double speedModifier, float probability) {
        super(mob, speedModifier);
    }

    @Override public String rineGoalKey() { return "water_avoiding_random_stroll"; }
}
