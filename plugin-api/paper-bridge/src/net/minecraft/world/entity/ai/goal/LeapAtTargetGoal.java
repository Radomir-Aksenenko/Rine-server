package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.Mob;

import java.util.EnumSet;

public class LeapAtTargetGoal extends Goal {
    private final Mob mob;
    private final float yd;

    public LeapAtTargetGoal(Mob mob, float yd) {
        this.mob = mob;
        this.yd = yd;
        setFlags(EnumSet.of(Flag.JUMP, Flag.MOVE));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "leap_at_target"; }
}
