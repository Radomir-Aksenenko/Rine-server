package net.minecraft.world.entity.ai.goal;

import it.unimi.dsi.fastutil.objects.ObjectLinkedOpenHashSet;
import rine.paper.NativeBridge;
import rine.paper.RineJson;

import java.util.Collection;
import java.util.EnumMap;
import java.util.EnumSet;
import java.util.Iterator;
import java.util.Map;
import java.util.Set;
import java.util.function.IntSupplier;
import java.util.function.Predicate;

/**
 * Vanilla 26.3 {@code net.minecraft.world.entity.ai.goal.GoalSelector}.
 * Exposes {@code availableGoals} and {@code lockedFlags} with exact Vanilla types and names,
 * while syncing mutations (both API and direct reflection on {@code availableGoals}) to Rust.
 */
public class GoalSelector {
    private static final WrappedGoal NO_GOAL = new WrappedGoal(Integer.MAX_VALUE, new Goal() {
        @Override
        public boolean canUse() { return false; }
    }) {
        @Override
        public boolean isRunning() { return false; }
    };

    private final Map<Goal.Flag, WrappedGoal> lockedFlags = new EnumMap<>(Goal.Flag.class);
    private final Set<WrappedGoal> availableGoals = new SyncingGoalSet();
    private final EnumSet<Goal.Flag> goalTypes = EnumSet.noneOf(Goal.Flag.class);
    private final IntSupplier entityIdSupplier;
    private final boolean targetSelector;
    private boolean suppressSync = false;

    public GoalSelector() {
        this(() -> 0, false);
    }

    public GoalSelector(int entityId, boolean targetSelector) {
        this(() -> entityId, targetSelector);
    }

    public GoalSelector(IntSupplier entityIdSupplier, boolean targetSelector) {
        this.entityIdSupplier = entityIdSupplier != null ? entityIdSupplier : () -> 0;
        this.targetSelector = targetSelector;
    }

    public void setSuppressSync(boolean suppressSync) {
        this.suppressSync = suppressSync;
    }

    public void addGoal(int prio, Goal goal) {
        if (goal != null) {
            this.availableGoals.add(new WrappedGoal(prio, goal));
        }
    }

    public void removeAllGoals(Predicate<Goal> predicate) {
        for (WrappedGoal availableGoal : this.availableGoals) {
            if (predicate.test(availableGoal.getGoal()) && availableGoal.isRunning()) {
                availableGoal.stop();
            }
        }
        this.availableGoals.removeIf(wg -> predicate.test(wg.getGoal()));
    }

    public void removeGoal(Goal toRemove) {
        removeAllGoals(goal -> goal == toRemove);
    }

    public Set<WrappedGoal> getAvailableGoals() {
        return this.availableGoals;
    }

    public void disableControlFlag(Goal.Flag flag) {
        if (flag != null && this.goalTypes.add(flag)) {
            syncDisabledFlags();
        }
    }

    public void enableControlFlag(Goal.Flag flag) {
        if (flag != null && this.goalTypes.remove(flag)) {
            syncDisabledFlags();
        }
    }

    public void setControlFlag(Goal.Flag flag, boolean enabled) {
        if (enabled) enableControlFlag(flag);
        else disableControlFlag(flag);
    }

    public boolean hasTasks() {
        for (WrappedGoal task : this.availableGoals) {
            if (task.isRunning()) return true;
        }
        return false;
    }

    public boolean hasCustomJavaGoals() {
        for (WrappedGoal wg : this.availableGoals) {
            if (wg.getGoal().rineGoalKey() == null) {
                return true;
            }
        }
        return false;
    }

    public void tick() {
        for (WrappedGoal goal : this.availableGoals) {
            if (goal.isRunning() && (goalContainsAnyFlags(goal) || !goal.canContinueToUse())) {
                goal.stop();
            }
        }
        this.lockedFlags.entrySet().removeIf(entry -> !entry.getValue().isRunning());
        for (WrappedGoal goal : this.availableGoals) {
            if (!goal.isRunning() && !goalContainsAnyFlags(goal) && goalCanBeReplacedForAllFlags(goal) && goal.canUse()) {
                for (Goal.Flag flag : goal.getFlags()) {
                    WrappedGoal current = this.lockedFlags.getOrDefault(flag, NO_GOAL);
                    current.stop();
                    this.lockedFlags.put(flag, goal);
                }
                goal.start();
            }
        }
        tickRunningGoals(true);
    }

    public void tickRunningGoals(boolean forceTickAllRunningGoals) {
        for (WrappedGoal goal : this.availableGoals) {
            if (goal.isRunning() && (forceTickAllRunningGoals || goal.requiresUpdateEveryTick())) {
                goal.tick();
            }
        }
    }

    private boolean goalContainsAnyFlags(WrappedGoal goal) {
        for (Goal.Flag f : goal.getFlags()) {
            if (this.goalTypes.contains(f)) return true;
        }
        return false;
    }

    private boolean goalCanBeReplacedForAllFlags(WrappedGoal goal) {
        for (Goal.Flag f : goal.getFlags()) {
            if (!this.lockedFlags.getOrDefault(f, NO_GOAL).canBeReplacedBy(goal)) {
                return false;
            }
        }
        return true;
    }

    private void syncAdd(WrappedGoal wg) {
        int eid = entityIdSupplier.getAsInt();
        if (suppressSync || eid == 0) return;
        String key = wg.getGoal().rineGoalKey();
        if (key == null) return;
        Double spd = wg.getGoal().rineSpeedMod();
        int prio = Math.max(0, Math.min(255, wg.getPriority()));
        String opJson = spd != null
            ? RineJson.obj("op", "add_kind", "priority", prio, "kind", key, "speed", spd)
            : RineJson.obj("op", "add_kind", "priority", prio, "kind", key);
        pushGoalOp(eid, opJson);
    }

    private void syncRemove(WrappedGoal wg) {
        int eid = entityIdSupplier.getAsInt();
        if (suppressSync || eid == 0) return;
        String key = wg.getGoal().rineGoalKey();
        if (key == null) return;
        pushGoalOp(eid, RineJson.obj("op", "remove_kind", "kind", key));
    }

    private void syncClear() {
        int eid = entityIdSupplier.getAsInt();
        if (suppressSync || eid == 0) return;
        pushGoalOp(eid, RineJson.obj("op", "clear"));
    }

    private void syncDisabledFlags() {
        int eid = entityIdSupplier.getAsInt();
        if (suppressSync || eid == 0) return;
        int mask = 0;
        for (Goal.Flag f : goalTypes) {
            mask |= (1 << f.ordinal());
        }
        pushGoalOp(eid, RineJson.obj("op", "set_disabled_flags", "mask", mask));
    }

    private void pushGoalOp(int eid, String opJson) {
        String payload = "{\"action\":\"mutate_mob_goals\",\"entity_id\":" + eid
            + ",\"target_selector\":" + targetSelector
            + ",\"op\":" + opJson + "}";
        NativeBridge.pushAction(payload);
    }

    private final class SyncingGoalSet extends ObjectLinkedOpenHashSet<WrappedGoal> {
        @Override
        public boolean add(WrappedGoal wg) {
            boolean added = super.add(wg);
            if (added) syncAdd(wg);
            return added;
        }

        @Override
        public boolean remove(Object o) {
            boolean removed = super.remove(o);
            if (removed && o instanceof WrappedGoal wg) syncRemove(wg);
            return removed;
        }

        @Override
        public void clear() {
            super.clear();
            syncClear();
        }

        @Override
        public boolean removeIf(Predicate<? super WrappedGoal> filter) {
            boolean any = false;
            Iterator<WrappedGoal> it = iterator();
            while (it.hasNext()) {
                WrappedGoal wg = it.next();
                if (filter.test(wg)) {
                    it.remove();
                    any = true;
                }
            }
            return any;
        }

        @Override
        public boolean removeAll(Collection<?> c) {
            boolean any = false;
            for (Object o : c) {
                any |= remove(o);
            }
            return any;
        }

        @Override
        public it.unimi.dsi.fastutil.objects.ObjectListIterator<WrappedGoal> iterator() {
            it.unimi.dsi.fastutil.objects.ObjectListIterator<WrappedGoal> base = super.iterator();
            return new it.unimi.dsi.fastutil.objects.ObjectListIterator<>() {
                private WrappedGoal current;

                @Override
                public boolean hasNext() {
                    return base.hasNext();
                }

                @Override
                public WrappedGoal next() {
                    current = base.next();
                    return current;
                }

                @Override
                public boolean hasPrevious() {
                    return base.hasPrevious();
                }

                @Override
                public WrappedGoal previous() {
                    current = base.previous();
                    return current;
                }

                @Override
                public int nextIndex() {
                    return base.nextIndex();
                }

                @Override
                public int previousIndex() {
                    return base.previousIndex();
                }

                @Override
                public void remove() {
                    base.remove();
                    if (current != null) syncRemove(current);
                }
            };
        }
    }
}
