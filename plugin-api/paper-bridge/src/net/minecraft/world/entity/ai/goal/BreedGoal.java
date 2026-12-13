package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.animal.Animal;

import java.util.EnumSet;

public class BreedGoal extends Goal {
    protected final Animal animal;
    private final double speedModifier;

    public BreedGoal(Animal animal, double speedModifier) {
        this.animal = animal;
        this.speedModifier = speedModifier;
        setFlags(EnumSet.of(Flag.MOVE, Flag.LOOK));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "breed"; }
    @Override public Double rineSpeedMod() { return speedModifier; }
}
