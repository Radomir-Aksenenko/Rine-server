package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.animal.Animal;

public class FollowParentGoal extends Goal {
    private final Animal animal;
    private final double speedModifier;

    public FollowParentGoal(Animal animal, double speedModifier) {
        this.animal = animal;
        this.speedModifier = speedModifier;
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "follow_parent"; }
    @Override public Double rineSpeedMod() { return speedModifier; }
}
