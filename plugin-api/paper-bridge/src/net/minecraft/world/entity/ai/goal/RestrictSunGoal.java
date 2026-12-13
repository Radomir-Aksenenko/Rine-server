package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.PathfinderMob;

public class RestrictSunGoal extends Goal {
    private final PathfinderMob mob;

    public RestrictSunGoal(PathfinderMob mob) {
        this.mob = mob;
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "restrict_sun"; }
}
