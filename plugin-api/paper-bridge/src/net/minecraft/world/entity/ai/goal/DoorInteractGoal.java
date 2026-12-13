package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.Mob;

public abstract class DoorInteractGoal extends Goal {
    protected final Mob mob;

    public DoorInteractGoal(Mob mob) {
        this.mob = mob;
    }

    @Override public boolean canUse() { return false; }
}
