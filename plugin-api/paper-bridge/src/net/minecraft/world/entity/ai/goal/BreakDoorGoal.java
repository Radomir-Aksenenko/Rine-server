package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.Mob;

public class BreakDoorGoal extends DoorInteractGoal {
    public BreakDoorGoal(Mob mob) {
        super(mob);
    }

    @Override public String rineGoalKey() { return "break_door"; }
}
