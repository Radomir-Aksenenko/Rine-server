package rine.paper;

import com.destroystokyo.paper.entity.ai.Goal;
import com.destroystokyo.paper.entity.ai.GoalKey;
import com.destroystokyo.paper.entity.ai.GoalType;
import com.destroystokyo.paper.entity.ai.MobGoals;
import net.minecraft.world.entity.ai.goal.GoalSelector;
import net.minecraft.world.entity.ai.goal.WrappedGoal;
import org.bukkit.NamespacedKey;
import org.bukkit.craftbukkit.entity.CraftMob;
import org.bukkit.entity.Mob;

import java.util.ArrayList;
import java.util.Collection;
import java.util.EnumSet;
import java.util.List;

/**
 * Paper 26.3 {@link MobGoals} implementation backed by {@link CraftMob#getHandle()}'s
 * {@code goalSelector} and {@code targetSelector} (which sync directly to Rust {@code GoalSelector}).
 */
public final class RineMobGoals implements MobGoals {
    private static GoalSelector selectorFor(Mob mob, boolean target) {
        if (mob instanceof CraftMob cm) {
            net.minecraft.world.entity.Mob handle = cm.getHandle();
            return target ? handle.targetSelector : handle.goalSelector;
        }
        return null;
    }

    private static net.minecraft.world.entity.ai.goal.Goal.Flag toNmsFlag(GoalType t) {
        return switch (t) {
            case MOVE -> net.minecraft.world.entity.ai.goal.Goal.Flag.MOVE;
            case LOOK -> net.minecraft.world.entity.ai.goal.Goal.Flag.LOOK;
            case JUMP -> net.minecraft.world.entity.ai.goal.Goal.Flag.JUMP;
            case TARGET -> net.minecraft.world.entity.ai.goal.Goal.Flag.TARGET;
            default -> null;
        };
    }

    private static GoalType toPaperType(net.minecraft.world.entity.ai.goal.Goal.Flag f) {
        return switch (f) {
            case MOVE -> GoalType.MOVE;
            case LOOK -> GoalType.LOOK;
            case JUMP -> GoalType.JUMP;
            case TARGET -> GoalType.TARGET;
        };
    }

    private static <T extends Mob> Goal<T> wrapAsPaper(WrappedGoal wg) {
        net.minecraft.world.entity.ai.goal.Goal nms = wg.getGoal();
        if (nms instanceof PaperGoalAdapter<?> pga) {
            @SuppressWarnings("unchecked")
            Goal<T> cast = (Goal<T>) pga.paperGoal;
            return cast;
        }
        String keyName = nms.rineGoalKey() != null ? nms.rineGoalKey() : nms.getClass().getSimpleName().toLowerCase();
        @SuppressWarnings("unchecked")
        GoalKey<T> key = (GoalKey<T>) GoalKey.of(Mob.class, NamespacedKey.minecraft(keyName));
        EnumSet<GoalType> types = EnumSet.noneOf(GoalType.class);
        for (net.minecraft.world.entity.ai.goal.Goal.Flag f : nms.getFlags()) {
            types.add(toPaperType(f));
        }
        return new Goal<>() {
            @Override public boolean shouldActivate() { return nms.canUse(); }
            @Override public boolean shouldStayActive() { return nms.canContinueToUse(); }
            @Override public void start() { nms.start(); }
            @Override public void stop() { nms.stop(); }
            @Override public void tick() { nms.tick(); }
            @Override public GoalKey<T> getKey() { return key; }
            @Override public EnumSet<GoalType> getTypes() { return types; }
        };
    }

    private static final class PaperGoalAdapter<T extends Mob> extends net.minecraft.world.entity.ai.goal.Goal {
        final Goal<T> paperGoal;

        PaperGoalAdapter(Goal<T> paperGoal) {
            this.paperGoal = paperGoal;
            EnumSet<Flag> flags = EnumSet.noneOf(Flag.class);
            if (paperGoal.getTypes() != null) {
                for (GoalType gt : paperGoal.getTypes()) {
                    Flag f = toNmsFlag(gt);
                    if (f != null) flags.add(f);
                }
            }
            setFlags(flags);
        }

        @Override public boolean canUse() { return paperGoal.shouldActivate(); }
        @Override public boolean canContinueToUse() { return paperGoal.shouldStayActive(); }
        @Override public void start() { paperGoal.start(); }
        @Override public void stop() { paperGoal.stop(); }
        @Override public void tick() { paperGoal.tick(); }
    }

    @Override
    public <T extends Mob> void addGoal(T mob, int priority, Goal<T> goal) {
        if (mob == null || goal == null) return;
        boolean isTarget = goal.getTypes() != null && goal.getTypes().contains(GoalType.TARGET);
        GoalSelector sel = selectorFor(mob, isTarget);
        if (sel != null) sel.addGoal(priority, new PaperGoalAdapter<>(goal));
    }

    @Override
    public <T extends Mob> void removeGoal(T mob, Goal<T> goal) {
        if (mob == null || goal == null) return;
        for (boolean t : new boolean[] { false, true }) {
            GoalSelector sel = selectorFor(mob, t);
            if (sel != null) {
                sel.removeAllGoals(g -> g instanceof PaperGoalAdapter<?> p && p.paperGoal == goal);
            }
        }
    }

    @Override
    public <T extends Mob> void removeAllGoals(T mob) {
        if (mob == null) return;
        for (boolean t : new boolean[] { false, true }) {
            GoalSelector sel = selectorFor(mob, t);
            if (sel != null) sel.getAvailableGoals().clear();
        }
    }

    @Override
    public <T extends Mob> void removeAllGoals(T mob, GoalType type) {
        if (mob == null || type == null) return;
        net.minecraft.world.entity.ai.goal.Goal.Flag flag = toNmsFlag(type);
        if (flag == null) return;
        for (boolean t : new boolean[] { false, true }) {
            GoalSelector sel = selectorFor(mob, t);
            if (sel != null) sel.removeAllGoals(g -> g.hasFlag(flag));
        }
    }

    @Override
    public <T extends Mob> void removeGoal(T mob, GoalKey<T> key) {
        if (mob == null || key == null) return;
        String target = key.getNamespacedKey().getKey();
        for (boolean t : new boolean[] { false, true }) {
            GoalSelector sel = selectorFor(mob, t);
            if (sel != null) {
                sel.removeAllGoals(g -> {
                    if (g instanceof PaperGoalAdapter<?> p) return key.equals(p.paperGoal.getKey());
                    return target.equals(g.rineGoalKey());
                });
            }
        }
    }

    @Override
    public <T extends Mob> boolean hasGoal(T mob, GoalKey<T> key) {
        return getGoal(mob, key) != null;
    }

    @Override
    public <T extends Mob> Goal<T> getGoal(T mob, GoalKey<T> key) {
        Collection<Goal<T>> matches = getGoals(mob, key);
        return matches.isEmpty() ? null : matches.iterator().next();
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getGoals(T mob, GoalKey<T> key) {
        List<Goal<T>> out = new ArrayList<>();
        if (mob == null || key == null) return out;
        String target = key.getNamespacedKey().getKey();
        for (boolean t : new boolean[] { false, true }) {
            GoalSelector sel = selectorFor(mob, t);
            if (sel == null) continue;
            for (WrappedGoal wg : sel.getAvailableGoals()) {
                net.minecraft.world.entity.ai.goal.Goal g = wg.getGoal();
                boolean match = (g instanceof PaperGoalAdapter<?> p && key.equals(p.paperGoal.getKey()))
                    || target.equals(g.rineGoalKey());
                if (match) out.add(wrapAsPaper(wg));
            }
        }
        return out;
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getAllGoals(T mob) {
        List<Goal<T>> out = new ArrayList<>();
        if (mob == null) return out;
        for (boolean t : new boolean[] { false, true }) {
            GoalSelector sel = selectorFor(mob, t);
            if (sel == null) continue;
            for (WrappedGoal wg : sel.getAvailableGoals()) out.add(wrapAsPaper(wg));
        }
        return out;
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getAllGoals(T mob, GoalType type) {
        List<Goal<T>> out = new ArrayList<>();
        if (mob == null || type == null) return out;
        net.minecraft.world.entity.ai.goal.Goal.Flag flag = toNmsFlag(type);
        if (flag == null) return out;
        for (boolean t : new boolean[] { false, true }) {
            GoalSelector sel = selectorFor(mob, t);
            if (sel == null) continue;
            for (WrappedGoal wg : sel.getAvailableGoals()) {
                if (wg.getGoal().hasFlag(flag)) out.add(wrapAsPaper(wg));
            }
        }
        return out;
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getAllGoalsWithout(T mob, GoalType type) {
        List<Goal<T>> out = new ArrayList<>();
        if (mob == null || type == null) return out;
        net.minecraft.world.entity.ai.goal.Goal.Flag flag = toNmsFlag(type);
        for (boolean t : new boolean[] { false, true }) {
            GoalSelector sel = selectorFor(mob, t);
            if (sel == null) continue;
            for (WrappedGoal wg : sel.getAvailableGoals()) {
                if (flag == null || !wg.getGoal().hasFlag(flag)) out.add(wrapAsPaper(wg));
            }
        }
        return out;
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getRunningGoals(T mob) {
        List<Goal<T>> out = new ArrayList<>();
        if (mob == null) return out;
        for (boolean t : new boolean[] { false, true }) {
            GoalSelector sel = selectorFor(mob, t);
            if (sel == null) continue;
            for (WrappedGoal wg : sel.getAvailableGoals()) {
                if (wg.isRunning()) out.add(wrapAsPaper(wg));
            }
        }
        return out;
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getRunningGoals(T mob, GoalType type) {
        List<Goal<T>> out = new ArrayList<>();
        if (mob == null || type == null) return out;
        net.minecraft.world.entity.ai.goal.Goal.Flag flag = toNmsFlag(type);
        if (flag == null) return out;
        for (boolean t : new boolean[] { false, true }) {
            GoalSelector sel = selectorFor(mob, t);
            if (sel == null) continue;
            for (WrappedGoal wg : sel.getAvailableGoals()) {
                if (wg.isRunning() && wg.getGoal().hasFlag(flag)) out.add(wrapAsPaper(wg));
            }
        }
        return out;
    }

    @Override
    public <T extends Mob> Collection<Goal<T>> getRunningGoalsWithout(T mob, GoalType type) {
        List<Goal<T>> out = new ArrayList<>();
        if (mob == null || type == null) return out;
        net.minecraft.world.entity.ai.goal.Goal.Flag flag = toNmsFlag(type);
        for (boolean t : new boolean[] { false, true }) {
            GoalSelector sel = selectorFor(mob, t);
            if (sel == null) continue;
            for (WrappedGoal wg : sel.getAvailableGoals()) {
                if (wg.isRunning() && (flag == null || !wg.getGoal().hasFlag(flag))) out.add(wrapAsPaper(wg));
            }
        }
        return out;
    }
}
