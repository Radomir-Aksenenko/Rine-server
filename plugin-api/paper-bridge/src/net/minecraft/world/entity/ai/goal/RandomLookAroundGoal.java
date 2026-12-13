package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.Mob;

import java.util.EnumSet;

public class RandomLookAroundGoal extends Goal {
    private final Mob mob;

    public RandomLookAroundGoal(Mob mob) {
        this.mob = mob;
        setFlags(EnumSet.of(Flag.MOVE, Flag.LOOK));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "random_look_around"; }
}
