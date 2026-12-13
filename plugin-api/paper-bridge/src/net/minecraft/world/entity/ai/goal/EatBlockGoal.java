package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.Mob;

import java.util.EnumSet;

public class EatBlockGoal extends Goal {
    private final Mob mob;

    public EatBlockGoal(Mob mob) {
        this.mob = mob;
        setFlags(EnumSet.of(Flag.MOVE, Flag.LOOK, Flag.JUMP));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "eat_block"; }
}
