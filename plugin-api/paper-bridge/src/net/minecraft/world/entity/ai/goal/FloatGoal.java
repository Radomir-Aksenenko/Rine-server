package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.Mob;

import java.util.EnumSet;

public class FloatGoal extends Goal {
    private final Mob mob;

    public FloatGoal(Mob mob) {
        this.mob = mob;
        setFlags(EnumSet.of(Flag.JUMP));
    }

    @Override public boolean canUse() { return mob != null && mob.isAlive(); }
    @Override public String rineGoalKey() { return "float"; }
}
