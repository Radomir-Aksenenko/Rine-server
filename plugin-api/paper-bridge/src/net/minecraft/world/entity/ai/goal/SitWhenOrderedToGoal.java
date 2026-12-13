package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.TamableAnimal;

import java.util.EnumSet;

public class SitWhenOrderedToGoal extends Goal {
    private final TamableAnimal mob;

    public SitWhenOrderedToGoal(TamableAnimal mob) {
        this.mob = mob;
        setFlags(EnumSet.of(Flag.JUMP, Flag.MOVE));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "sit_when_ordered_to"; }
}
