package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.monster.Creeper;

import java.util.EnumSet;

public class SwellGoal extends Goal {
    private final Creeper creeper;

    public SwellGoal(Creeper creeper) {
        this.creeper = creeper;
        setFlags(EnumSet.of(Flag.MOVE));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "swell"; }
}
