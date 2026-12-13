package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.monster.Monster;

import java.util.EnumSet;

public class RangedCrossbowAttackGoal<T extends Monster> extends Goal {
    private final T mob;
    private final double speedModifier;

    public RangedCrossbowAttackGoal(T mob, double speedModifier, float attackRadius) {
        this.mob = mob;
        this.speedModifier = speedModifier;
        setFlags(EnumSet.of(Flag.MOVE, Flag.LOOK));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "ranged_crossbow_attack"; }
    @Override public Double rineSpeedMod() { return speedModifier; }
}
