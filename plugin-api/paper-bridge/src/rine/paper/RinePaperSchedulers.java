package rine.paper;

import io.papermc.paper.threadedregions.scheduler.AsyncScheduler;
import io.papermc.paper.threadedregions.scheduler.EntityScheduler;
import io.papermc.paper.threadedregions.scheduler.GlobalRegionScheduler;
import io.papermc.paper.threadedregions.scheduler.RegionScheduler;
import io.papermc.paper.threadedregions.scheduler.ScheduledTask;
import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.plugin.Plugin;
import org.bukkit.scheduler.BukkitTask;

import java.util.ArrayList;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;
import java.util.function.Consumer;

/**
 * Paper / Folia regional and async scheduler implementations (`GlobalRegionScheduler`,
 * `RegionScheduler`, `AsyncScheduler`, `EntityScheduler`) backed by `RineScheduler`.
 */
public final class RinePaperSchedulers {
    private final RineScheduler scheduler;
    private final GlobalRegionScheduler globalRegionScheduler;
    private final RegionScheduler regionScheduler;
    private final AsyncScheduler asyncScheduler;
    private final Map<Plugin, java.util.List<ScheduledTaskImpl>> asyncTasksByPlugin = new ConcurrentHashMap<>();
    private final Map<Plugin, java.util.List<ScheduledTaskImpl>> globalTasksByPlugin = new ConcurrentHashMap<>();

    public RinePaperSchedulers(RineScheduler scheduler) {
        this.scheduler = scheduler;
        this.globalRegionScheduler = new RineGlobalRegionScheduler();
        this.regionScheduler = new RineRegionScheduler();
        this.asyncScheduler = new RineAsyncScheduler();
    }

    public GlobalRegionScheduler globalRegionScheduler() { return globalRegionScheduler; }
    public RegionScheduler regionScheduler() { return regionScheduler; }
    public AsyncScheduler asyncScheduler() { return asyncScheduler; }

    public EntityScheduler entityScheduler(BooleanSupplier isValid) {
        return new RineEntityScheduler(isValid);
    }

    public void shutdown() {
        for (java.util.List<ScheduledTaskImpl> list : new ArrayList<>(asyncTasksByPlugin.values())) {
            for (ScheduledTaskImpl st : new ArrayList<>(list)) {
                st.cancel();
            }
        }
        asyncTasksByPlugin.clear();
        for (java.util.List<ScheduledTaskImpl> list : new ArrayList<>(globalTasksByPlugin.values())) {
            for (ScheduledTaskImpl st : new ArrayList<>(list)) {
                st.cancel();
            }
        }
        globalTasksByPlugin.clear();
    }

    private static final class ScheduledTaskImpl implements ScheduledTask {
        private final Plugin plugin;
        private final boolean repeating;
        private volatile ExecutionState state = ExecutionState.IDLE;
        private volatile Runnable cancelHook;

        ScheduledTaskImpl(Plugin plugin, boolean repeating) {
            this.plugin = plugin;
            this.repeating = repeating;
        }

        @Override
        public boolean isCancelled() {
            return state == ExecutionState.CANCELLED || state == ExecutionState.CANCELLED_RUNNING;
        }

        void setCancelHook(Runnable hook) {
            this.cancelHook = hook;
            if (isCancelled() && hook != null) {
                hook.run();
            }
        }

        void runAction(Consumer<ScheduledTask> task) {
            if (state == ExecutionState.CANCELLED || state == ExecutionState.CANCELLED_RUNNING) return;
            state = ExecutionState.RUNNING;
            try {
                task.accept(this);
            } catch (Throwable t) {
                rine.api.Log.error("ScheduledTask threw", t);
            } finally {
                if (state == ExecutionState.CANCELLED_RUNNING) {
                    state = ExecutionState.CANCELLED;
                } else if (!repeating && state == ExecutionState.RUNNING) {
                    state = ExecutionState.FINISHED;
                } else if (repeating && state == ExecutionState.RUNNING) {
                    state = ExecutionState.IDLE;
                }
            }
        }

        @Override public Plugin getOwningPlugin() { return plugin; }
        @Override public boolean isRepeatingTask() { return repeating; }
        @Override public ExecutionState getExecutionState() { return state; }

        @Override
        public CancelledState cancel() {
            if (state == ExecutionState.CANCELLED || state == ExecutionState.CANCELLED_RUNNING) {
                return repeating ? CancelledState.NEXT_RUNS_CANCELLED_ALREADY : CancelledState.CANCELLED_ALREADY;
            }
            if (state == ExecutionState.FINISHED) {
                return CancelledState.ALREADY_EXECUTED;
            }
            boolean wasRunning = state == ExecutionState.RUNNING;
            state = wasRunning ? ExecutionState.CANCELLED_RUNNING : ExecutionState.CANCELLED;
            Runnable hook = cancelHook;
            if (hook != null) hook.run();
            if (repeating) {
                return wasRunning ? CancelledState.NEXT_RUNS_CANCELLED : CancelledState.CANCELLED_BY_CALLER;
            }
            return wasRunning ? CancelledState.RUNNING : CancelledState.CANCELLED_BY_CALLER;
        }
    }

    private final class RineGlobalRegionScheduler implements GlobalRegionScheduler {
        @Override
        public void execute(Plugin plugin, Runnable run) {
            scheduler.runTask(plugin, run);
        }

        @Override
        public ScheduledTask run(Plugin plugin, Consumer<ScheduledTask> task) {
            return runDelayed(plugin, task, 0L);
        }

        @Override
        public ScheduledTask runDelayed(Plugin plugin, Consumer<ScheduledTask> task, long delayTicks) {
            ScheduledTaskImpl st = new ScheduledTaskImpl(plugin, false);
            var list = globalTasksByPlugin.computeIfAbsent(plugin, p -> new java.util.concurrent.CopyOnWriteArrayList<>());
            list.add(st);
            AtomicReference<BukkitTask> btRef = new AtomicReference<>();
            st.setCancelHook(() -> {
                BukkitTask bt = btRef.get();
                if (bt != null) bt.cancel();
                list.remove(st);
            });
            BukkitTask bt = scheduler.runTaskLater(plugin, () -> {
                list.remove(st);
                st.runAction(task);
            }, delayTicks);
            btRef.set(bt);
            if (st.isCancelled()) {
                bt.cancel();
                list.remove(st);
            }
            return st;
        }

        @Override
        public ScheduledTask runAtFixedRate(Plugin plugin, Consumer<ScheduledTask> task, long initialDelayTicks, long periodTicks) {
            ScheduledTaskImpl st = new ScheduledTaskImpl(plugin, true);
            var list = globalTasksByPlugin.computeIfAbsent(plugin, p -> new java.util.concurrent.CopyOnWriteArrayList<>());
            list.add(st);
            AtomicReference<BukkitTask> btRef = new AtomicReference<>();
            st.setCancelHook(() -> {
                BukkitTask bt = btRef.get();
                if (bt != null) bt.cancel();
                list.remove(st);
            });
            BukkitTask bt = scheduler.runTaskTimer(plugin, () -> {
                if (st.isCancelled()) {
                    BukkitTask cur = btRef.get();
                    if (cur != null) cur.cancel();
                    list.remove(st);
                    return;
                }
                st.runAction(task);
            }, initialDelayTicks, periodTicks);
            btRef.set(bt);
            if (st.isCancelled()) {
                bt.cancel();
                list.remove(st);
            }
            return st;
        }

        @Override
        public void cancelTasks(Plugin plugin) {
            if (plugin == null) return;
            var list = globalTasksByPlugin.remove(plugin);
            if (list != null) {
                for (ScheduledTaskImpl st : new ArrayList<>(list)) {
                    st.cancel();
                }
            }
            scheduler.cancelTasks(plugin);
        }
    }

    private final class RineRegionScheduler implements RegionScheduler {
        @Override
        public void execute(Plugin plugin, World world, int chunkX, int chunkZ, Runnable run) {
            scheduler.runTask(plugin, run);
        }

        @Override
        public ScheduledTask run(Plugin plugin, World world, int chunkX, int chunkZ, Consumer<ScheduledTask> task) {
            return runDelayed(plugin, world, chunkX, chunkZ, task, 0L);
        }

        @Override
        public ScheduledTask runDelayed(Plugin plugin, World world, int chunkX, int chunkZ, Consumer<ScheduledTask> task, long delayTicks) {
            ScheduledTaskImpl st = new ScheduledTaskImpl(plugin, false);
            BukkitTask bt = scheduler.runTaskLater(plugin, () -> st.runAction(task), delayTicks);
            st.setCancelHook(bt::cancel);
            return st;
        }

        @Override
        public ScheduledTask runAtFixedRate(Plugin plugin, World world, int chunkX, int chunkZ, Consumer<ScheduledTask> task, long initialDelayTicks, long periodTicks) {
            ScheduledTaskImpl st = new ScheduledTaskImpl(plugin, true);
            BukkitTask bt = scheduler.runTaskTimer(plugin, () -> st.runAction(task), initialDelayTicks, periodTicks);
            st.setCancelHook(bt::cancel);
            return st;
        }
    }

    private final class RineAsyncScheduler implements AsyncScheduler {
        @Override
        public ScheduledTask runNow(Plugin plugin, Consumer<ScheduledTask> task) {
            return runDelayed(plugin, task, 0L, TimeUnit.MILLISECONDS);
        }

        @Override
        public ScheduledTask runDelayed(Plugin plugin, Consumer<ScheduledTask> task, long delay, TimeUnit unit) {
            ScheduledTaskImpl st = new ScheduledTaskImpl(plugin, false);
            var list = asyncTasksByPlugin.computeIfAbsent(plugin, p -> new java.util.concurrent.CopyOnWriteArrayList<>());
            list.add(st);
            AtomicReference<ScheduledFuture<?>> futRef = new AtomicReference<>();
            st.setCancelHook(() -> {
                ScheduledFuture<?> sf = futRef.get();
                if (sf != null) sf.cancel(false);
                list.remove(st);
            });
            ScheduledFuture<?> f = scheduler.scheduleAsyncWallClock(() -> {
                list.remove(st);
                st.runAction(task);
            }, delay, unit);
            futRef.set(f);
            if (st.isCancelled()) {
                f.cancel(false);
                list.remove(st);
            }
            return st;
        }

        @Override
        public ScheduledTask runAtFixedRate(Plugin plugin, Consumer<ScheduledTask> task, long initialDelay, long period, TimeUnit unit) {
            ScheduledTaskImpl st = new ScheduledTaskImpl(plugin, true);
            var list = asyncTasksByPlugin.computeIfAbsent(plugin, p -> new java.util.concurrent.CopyOnWriteArrayList<>());
            list.add(st);
            AtomicReference<ScheduledFuture<?>> futRef = new AtomicReference<>();
            st.setCancelHook(() -> {
                ScheduledFuture<?> sf = futRef.get();
                if (sf != null) sf.cancel(false);
                list.remove(st);
            });
            ScheduledFuture<?> f = scheduler.scheduleAsyncWallClockAtFixedRate(() -> {
                if (st.isCancelled()) {
                    ScheduledFuture<?> sf = futRef.get();
                    if (sf != null) sf.cancel(false);
                    list.remove(st);
                    return;
                }
                st.runAction(task);
            }, initialDelay, period, unit);
            futRef.set(f);
            if (st.isCancelled()) {
                f.cancel(false);
                list.remove(st);
            }
            return st;
        }

        @Override
        public void cancelTasks(Plugin plugin) {
            if (plugin == null) return;
            var list = asyncTasksByPlugin.remove(plugin);
            if (list != null) {
                for (ScheduledTaskImpl st : new ArrayList<>(list)) {
                    st.cancel();
                }
            }
            scheduler.cancelTasks(plugin);
        }
    }

    private final class RineEntityScheduler implements EntityScheduler {
        private final BooleanSupplier isValid;

        RineEntityScheduler(BooleanSupplier isValid) {
            this.isValid = isValid;
        }

        @Override
        public boolean execute(Plugin plugin, Runnable run, Runnable retired, long delay) {
            if (!isValid.getAsBoolean()) {
                if (retired != null) scheduler.runTaskLater(plugin, retired, delay);
                return false;
            }
            scheduler.runTaskLater(plugin, () -> {
                if (isValid.getAsBoolean()) {
                    if (run != null) run.run();
                } else if (retired != null) {
                    retired.run();
                }
            }, delay);
            return true;
        }

        @Override
        public ScheduledTask run(Plugin plugin, Consumer<ScheduledTask> task, Runnable retired) {
            return runDelayed(plugin, task, retired, 0L);
        }

        @Override
        public ScheduledTask runDelayed(Plugin plugin, Consumer<ScheduledTask> task, Runnable retired, long delayTicks) {
            ScheduledTaskImpl st = new ScheduledTaskImpl(plugin, false);
            BukkitTask bt = scheduler.runTaskLater(plugin, () -> {
                if (isValid.getAsBoolean()) {
                    st.runAction(task);
                } else {
                    st.cancel();
                    if (retired != null) retired.run();
                }
            }, delayTicks);
            st.setCancelHook(bt::cancel);
            return st;
        }

        @Override
        public ScheduledTask runAtFixedRate(Plugin plugin, Consumer<ScheduledTask> task, Runnable retired, long initialDelayTicks, long periodTicks) {
            ScheduledTaskImpl st = new ScheduledTaskImpl(plugin, true);
            BukkitTask bt = scheduler.runTaskTimer(plugin, () -> {
                if (isValid.getAsBoolean()) {
                    st.runAction(task);
                } else {
                    st.cancel();
                    if (retired != null) retired.run();
                }
            }, initialDelayTicks, periodTicks);
            st.setCancelHook(bt::cancel);
            return st;
        }
    }
}
