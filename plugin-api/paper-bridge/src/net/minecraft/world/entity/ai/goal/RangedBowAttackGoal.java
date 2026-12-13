package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.monster.Monster;

import java.util.EnumSet;

public class RangedBowAttackGoal<T extends Monster> extends Goal {
    private final T mob;
    private final double speedModifier;

    public RangedBowAttackGoal(T mob, double speedModifier, int attackIntervalMin, float attackRadius) {
        this.mob = mob;
        this.speedModifier = speedModifier;
        setFlags(EnumSet.of(Flag.MOVE, Flag.LOOK));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "ranged_bow_attack"; }
    @Override public Double rineSpeedMod() { return speedModifier; }
}
