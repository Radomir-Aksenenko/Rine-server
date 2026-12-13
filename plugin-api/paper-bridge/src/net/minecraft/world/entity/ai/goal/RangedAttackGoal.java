package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.Mob;

import java.util.EnumSet;

public class RangedAttackGoal extends Goal {
    private final Mob mob;
    private final double speedModifier;

    public RangedAttackGoal(Mob mob, double speedModifier, int attackInterval, float attackRadius) {
        this.mob = mob;
        this.speedModifier = speedModifier;
        setFlags(EnumSet.of(Flag.MOVE, Flag.LOOK));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "ranged_attack"; }
    @Override public Double rineSpeedMod() { return speedModifier; }
}
