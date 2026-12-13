package net.minecraft.world.entity.ai.goal;

import java.util.EnumSet;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.goal.WrappedGoal`. */
public class WrappedGoal extends Goal {
    private final Goal goal;
    private final int priority;
    private boolean isRunning;

    public WrappedGoal(int priority, Goal goal) {
        this.priority = priority;
        this.goal = goal;
    }

    public boolean canBeReplacedBy(WrappedGoal goal) {
        return isInterruptable() && goal.getPriority() < getPriority();
    }

    @Override
    public boolean canUse() { return goal.canUse(); }

    @Override
    public boolean canContinueToUse() { return goal.canContinueToUse(); }

    @Override
    public boolean isInterruptable() { return goal.isInterruptable(); }

    @Override
    public void start() {
        if (!isRunning) {
            isRunning = true;
            goal.start();
        }
    }

    @Override
    public void stop() {
        if (isRunning) {
            isRunning = false;
            goal.stop();
        }
    }

    @Override
    public boolean requiresUpdateEveryTick() { return goal.requiresUpdateEveryTick(); }

    @Override
    public void tick() { goal.tick(); }

    @Override
    public void setFlags(EnumSet<Goal.Flag> requiredControlFlags) { goal.setFlags(requiredControlFlags); }

    @Override
    public EnumSet<Goal.Flag> getFlags() { return goal.getFlags(); }

    public boolean isRunning() { return isRunning; }
    public int getPriority() { return priority; }
    public Goal getGoal() { return goal; }

    @Override
    public boolean equals(Object o) {
        return this == o || (o != null && getClass() == o.getClass() && goal.equals(((WrappedGoal) o).goal));
    }

    @Override
    public int hashCode() {
        return goal.hashCode();
    }
}
