package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.animal.IronGolem;

import java.util.EnumSet;

public class OfferFlowerGoal extends Goal {
    private final IronGolem golem;

    public OfferFlowerGoal(IronGolem golem) {
        this.golem = golem;
        setFlags(EnumSet.of(Flag.MOVE, Flag.LOOK));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "offer_flower"; }
}
