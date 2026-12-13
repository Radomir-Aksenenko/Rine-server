package net.minecraft.world.entity.ai.goal;

import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.level.Level;

import java.util.EnumSet;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.goal.Goal`. */
public abstract class Goal {
    private final EnumSet<Flag> goalTypes = EnumSet.noneOf(Flag.class);

    public abstract boolean canUse();

    public boolean canContinueToUse() {
        return canUse();
    }

    public boolean isInterruptable() {
        return true;
    }

    public void start() {}
    public void stop() {}
    public boolean requiresUpdateEveryTick() { return false; }
    public void tick() {}

    public void setFlags(EnumSet<Flag> requiredControlFlags) {
        this.goalTypes.clear();
        if (requiredControlFlags != null) {
            this.goalTypes.addAll(requiredControlFlags);
        }
    }

    public EnumSet<Flag> getFlags() {
        return this.goalTypes;
    }

    public boolean hasFlag(Flag flag) {
        return this.goalTypes.contains(flag);
    }

    public void addFlag(Flag flag) {
        if (flag != null) this.goalTypes.add(flag);
    }

    protected int adjustedTickDelay(int ticks) {
        return requiresUpdateEveryTick() ? ticks : reducedTickDelay(ticks);
    }

    protected static int reducedTickDelay(int ticks) {
        return (ticks + 1) / 2;
    }

    protected static ServerLevel getServerLevel(Entity entity) {
        return (ServerLevel) entity.level();
    }

    protected static ServerLevel getServerLevel(Level level) {
        return (ServerLevel) level;
    }

    /** Internal Rine key for syncing standard vanilla goals to Rust `GoalSelector`; null for custom plugin goals. */
    public String rineGoalKey() {
        return null;
    }

    /** Optional speed modifier for Rust `GoalSelector`. */
    public Double rineSpeedMod() {
        return null;
    }

    @Override
    public String toString() {
        return getClass().getSimpleName();
    }

    public enum Flag {
        MOVE,
        LOOK,
        JUMP,
        TARGET
    }
}
