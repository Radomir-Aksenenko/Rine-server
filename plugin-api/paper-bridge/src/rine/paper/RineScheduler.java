package rine.paper;

import org.bukkit.plugin.Plugin;
import org.bukkit.scheduler.BukkitRunnable;
import org.bukkit.scheduler.BukkitScheduler;
import org.bukkit.scheduler.BukkitTask;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.Callable;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.Executor;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.Consumer;

/**
 * High-performance BukkitScheduler: sync tasks execute on the plugin thread in tick order
 * (and via a 50ms fallback timer if no ServerTick events arrive), async tasks run on a daemon pool
 * with full `ScheduledFuture<?>` tracking for cancellation, `isQueued`, and shutdown cleanup.
 */
@SuppressWarnings("deprecation")
public final class RineScheduler {
    private static final class TaskEntry {
        final int id;
        final Plugin owner;
        final Runnable runnable;
        final Consumer<? super BukkitTask> consumer;
        final boolean sync;
        final long initialDelayTicks;
        final long periodTicks;
        final long createdAtMs;
        long nextTick;
        volatile boolean cancelled;
        volatile boolean running;
        final AtomicBoolean ranOnce = new AtomicBoolean(false);
        volatile ScheduledFuture<?> future;
        BukkitTask bukkitTask;

        TaskEntry(
            int id,
            Plugin owner,
            Runnable runnable,
            Consumer<? super BukkitTask> consumer,
            boolean sync,
            long initialDelayTicks,
            long nextTick,
            long periodTicks
        ) {
            this.id = id;
            this.owner = owner;
            this.runnable = runnable;
            this.consumer = consumer;
            this.sync = sync;
            this.initialDelayTicks = initialDelayTicks;
            this.nextTick = nextTick;
            this.periodTicks = periodTicks;
            this.createdAtMs = System.currentTimeMillis();
        }

        void run() {
            if (consumer != null) {
                consumer.accept(bukkitTask);
            } else if (runnable != null) {
                runnable.run();
            }
        }
    }

    private final AtomicInteger nextId = new AtomicInteger(1);
    private final List<TaskEntry> syncTasks = new CopyOnWriteArrayList<>();
    private final Map<Integer, TaskEntry> tasksById = new ConcurrentHashMap<>();
    private final ScheduledExecutorService asyncPool = Executors.newScheduledThreadPool(2, r -> {
        Thread t = new Thread(r, "rine-plugin-async");
        t.setDaemon(true);
        return t;
    });
    private volatile long currentTick = 0;

    public BukkitScheduler asBukkit() {
        return Proxies.implement(BukkitScheduler.class, this);
    }

    public void tick(long serverTick) {
        currentTick = serverTick > 0 ? serverTick : currentTick + 1;
        for (TaskEntry e : syncTasks) {
            if (e.cancelled) {
                syncTasks.remove(e);
                tasksById.remove(e.id);
                continue;
            }
            if (currentTick >= e.nextTick) {
                if (e.periodTicks <= 0) {
                    if (!e.ranOnce.compareAndSet(false, true)) {
                        e.cancelled = true;
                        syncTasks.remove(e);
                        tasksById.remove(e.id);
                        continue;
                    }
                    ScheduledFuture<?> f = e.future;
                    if (f != null) f.cancel(false);
                }
                e.running = true;
                try {
                    e.run();
                } catch (Throwable t) {
                    rine.api.Log.error("scheduled task " + e.id + " threw", t);
                } finally {
                    e.running = false;
                }
                if (e.periodTicks > 0 && !e.cancelled) {
                    e.nextTick = currentTick + e.periodTicks;
                } else {
                    e.cancelled = true;
                    syncTasks.remove(e);
                    tasksById.remove(e.id);
                }
            }
        }
    }

    /** Executes due one-shot sync tasks on the primary plugin thread when no ServerTick loop is running. */
    public void pollHeadlessSyncFallback() {
        if (currentTick != 0) return;
        long now = System.currentTimeMillis();
        for (TaskEntry e : syncTasks) {
            if (currentTick != 0) return;
            if (e.cancelled) {
                syncTasks.remove(e);
                tasksById.remove(e.id);
                continue;
            }
            if (e.periodTicks <= 0 && now - e.createdAtMs >= Math.max(1L, e.initialDelayTicks) * 50L) {
                if (!e.ranOnce.compareAndSet(false, true)) {
                    e.cancelled = true;
                    syncTasks.remove(e);
                    tasksById.remove(e.id);
                    continue;
                }
                e.running = true;
                try {
                    e.run();
                } catch (Throwable t) {
                    rine.api.Log.error("scheduled task " + e.id + " threw", t);
                } finally {
                    e.running = false;
                    e.cancelled = true;
                    syncTasks.remove(e);
                    tasksById.remove(e.id);
                }
            }
        }
    }

    public BukkitTask runTask(Plugin plugin, Runnable task) {
        return runTaskLater(plugin, task, 0L);
    }

    public void runTask(Plugin plugin, Consumer<? super BukkitTask> task) {
        runTaskLater(plugin, task, 0L);
    }

    public BukkitTask runTask(Plugin plugin, BukkitRunnable task) {
        return runTask(plugin, (Runnable) task);
    }

    public BukkitTask runTaskLater(Plugin plugin, Runnable task, long delay) {
        return scheduleSyncLater(plugin, task, null, delay);
    }

    public void runTaskLater(Plugin plugin, Consumer<? super BukkitTask> task, long delay) {
        if (task == null) return;
        scheduleSyncLater(plugin, null, task, delay);
    }

    private BukkitTask scheduleSyncLater(Plugin plugin, Runnable runnable, Consumer<? super BukkitTask> consumer, long delay) {
        int id = nextId.getAndIncrement();
        long d = Math.max(0L, delay);
        TaskEntry entry = new TaskEntry(id, plugin, runnable, consumer, true, d, currentTick + d, -1L);
        BukkitTask bt = wrapTask(entry);
        tasksById.put(id, entry);
        syncTasks.add(entry);
        return bt;
    }

    public BukkitTask runTaskLater(Plugin plugin, BukkitRunnable task, long delay) {
        return runTaskLater(plugin, (Runnable) task, delay);
    }

    public int scheduleSyncDelayedTask(Plugin plugin, Runnable task) {
        return runTask(plugin, task).getTaskId();
    }

    public int scheduleSyncDelayedTask(Plugin plugin, BukkitRunnable task) {
        return runTask(plugin, (Runnable) task).getTaskId();
    }

    public int scheduleSyncDelayedTask(Plugin plugin, Runnable task, long delay) {
        return runTaskLater(plugin, task, delay).getTaskId();
    }

    public int scheduleSyncDelayedTask(Plugin plugin, BukkitRunnable task, long delay) {
        return runTaskLater(plugin, (Runnable) task, delay).getTaskId();
    }

    public int scheduleSyncRepeatingTask(Plugin plugin, Runnable task, long delay, long period) {
        return runTaskTimer(plugin, task, delay, period).getTaskId();
    }

    public int scheduleSyncRepeatingTask(Plugin plugin, BukkitRunnable task, long delay, long period) {
        return runTaskTimer(plugin, (Runnable) task, delay, period).getTaskId();
    }

    public int scheduleAsyncDelayedTask(Plugin plugin, Runnable task) {
        return runTaskAsynchronously(plugin, task).getTaskId();
    }

    public int scheduleAsyncDelayedTask(Plugin plugin, Runnable task, long delay) {
        return runTaskLaterAsynchronously(plugin, task, delay).getTaskId();
    }

    public int scheduleAsyncRepeatingTask(Plugin plugin, Runnable task, long delay, long period) {
        return runTaskTimerAsynchronously(plugin, task, delay, period).getTaskId();
    }

    public <T> Future<T> callSyncMethod(Plugin plugin, Callable<T> task) {
        CompletableFuture<T> fut = new CompletableFuture<>();
        runTask(plugin, () -> {
            try {
                fut.complete(task.call());
            } catch (Throwable t) {
                fut.completeExceptionally(t);
            }
        });
        return fut;
    }

    public boolean isQueued(int taskId) {
        TaskEntry e = tasksById.get(taskId);
        return e != null && !e.cancelled;
    }

    public boolean isCurrentlyRunning(int taskId) {
        TaskEntry e = tasksById.get(taskId);
        return e != null && e.running;
    }

    public List<BukkitTask> getPendingTasks() {
        List<BukkitTask> out = new ArrayList<>();
        for (TaskEntry e : tasksById.values()) {
            if (!e.cancelled && e.bukkitTask != null) out.add(e.bukkitTask);
        }
        return out;
    }

    public Executor getMainThreadExecutor(Plugin plugin) {
        return command -> {
            if (command != null) runTask(plugin, command);
        };
    }

    public BukkitTask runTaskTimer(Plugin plugin, Runnable task, long delay, long period) {
        return scheduleSyncTimer(plugin, task, null, delay, period);
    }

    public void runTaskTimer(Plugin plugin, Consumer<? super BukkitTask> task, long delay, long period) {
        if (task == null) return;
        scheduleSyncTimer(plugin, null, task, delay, period);
    }

    private BukkitTask scheduleSyncTimer(Plugin plugin, Runnable runnable, Consumer<? super BukkitTask> consumer, long delay, long period) {
        int id = nextId.getAndIncrement();
        long d = Math.max(0L, delay);
        TaskEntry entry = new TaskEntry(id, plugin, runnable, consumer, true, d, currentTick + d, Math.max(1L, period));
        BukkitTask bt = wrapTask(entry);
        tasksById.put(id, entry);
        syncTasks.add(entry);
        return bt;
    }

    public BukkitTask runTaskTimer(Plugin plugin, BukkitRunnable task, long delay, long period) {
        return runTaskTimer(plugin, (Runnable) task, delay, period);
    }

    public BukkitTask runTaskAsynchronously(Plugin plugin, Runnable task) {
        return runTaskLaterAsynchronously(plugin, task, 0L);
    }

    public void runTaskAsynchronously(Plugin plugin, Consumer<? super BukkitTask> task) {
        runTaskLaterAsynchronously(plugin, task, 0L);
    }

    public BukkitTask runTaskAsynchronously(Plugin plugin, BukkitRunnable task) {
        return runTaskAsynchronously(plugin, (Runnable) task);
    }

    public BukkitTask runTaskLaterAsynchronously(Plugin plugin, Runnable task, long delay) {
        return scheduleAsyncLater(plugin, task, null, delay);
    }

    public void runTaskLaterAsynchronously(Plugin plugin, Consumer<? super BukkitTask> task, long delay) {
        if (task == null) return;
        scheduleAsyncLater(plugin, null, task, delay);
    }

    private BukkitTask scheduleAsyncLater(Plugin plugin, Runnable runnable, Consumer<? super BukkitTask> consumer, long delay) {
        int id = nextId.getAndIncrement();
        long d = Math.max(0L, delay);
        TaskEntry entry = new TaskEntry(id, plugin, runnable, consumer, false, d, 0, -1);
        BukkitTask bt = wrapTask(entry);
        tasksById.put(id, entry);
        entry.future = asyncPool.schedule(() -> {
            if (!entry.cancelled) {
                entry.running = true;
                try {
                    entry.run();
                } catch (Throwable t) {
                    rine.api.Log.error("async task " + id + " threw", t);
                } finally {
                    entry.running = false;
                    entry.cancelled = true;
                    tasksById.remove(id);
                }
            }
        }, d * 50L, TimeUnit.MILLISECONDS);
        if (entry.cancelled) {
            entry.future.cancel(false);
            tasksById.remove(id);
        }
        return bt;
    }

    public BukkitTask runTaskLaterAsynchronously(Plugin plugin, BukkitRunnable task, long delay) {
        return runTaskLaterAsynchronously(plugin, (Runnable) task, delay);
    }

    public BukkitTask runTaskTimerAsynchronously(Plugin plugin, Runnable task, long delay, long period) {
        return scheduleAsyncTimer(plugin, task, null, delay, period);
    }

    public void runTaskTimerAsynchronously(Plugin plugin, Consumer<? super BukkitTask> task, long delay, long period) {
        if (task == null) return;
        scheduleAsyncTimer(plugin, null, task, delay, period);
    }

    private BukkitTask scheduleAsyncTimer(Plugin plugin, Runnable runnable, Consumer<? super BukkitTask> consumer, long delay, long period) {
        int id = nextId.getAndIncrement();
        long d = Math.max(0L, delay);
        long periodMs = Math.max(1L, period) * 50L;
        TaskEntry entry = new TaskEntry(id, plugin, runnable, consumer, false, d, 0, period);
        BukkitTask bt = wrapTask(entry);
        tasksById.put(id, entry);
        entry.future = asyncPool.scheduleAtFixedRate(() -> {
            if (entry.cancelled) {
                ScheduledFuture<?> f = entry.future;
                if (f != null) f.cancel(false);
                tasksById.remove(id);
                return;
            }
            entry.running = true;
            try {
                entry.run();
            } catch (Throwable t) {
                rine.api.Log.error("async timer " + id + " threw", t);
            } finally {
                entry.running = false;
            }
        }, d * 50L, periodMs, TimeUnit.MILLISECONDS);
        if (entry.cancelled) {
            entry.future.cancel(false);
            tasksById.remove(id);
        }
        return bt;
    }

    public BukkitTask runTaskTimerAsynchronously(Plugin plugin, BukkitRunnable task, long delay, long period) {
        return runTaskTimerAsynchronously(plugin, (Runnable) task, delay, period);
    }

    public ScheduledFuture<?> scheduleAsyncWallClock(Runnable r, long delay, TimeUnit unit) {
        return asyncPool.schedule(r, Math.max(0L, delay), unit);
    }

    public ScheduledFuture<?> scheduleAsyncWallClockAtFixedRate(Runnable r, long delay, long period, TimeUnit unit) {
        return asyncPool.scheduleAtFixedRate(r, Math.max(0L, delay), Math.max(1L, period), unit);
    }

    public void cancelTask(int taskId) {
        TaskEntry e = tasksById.remove(taskId);
        if (e != null) {
            cancelEntry(e);
        }
    }

    public void cancelTasks(Plugin plugin) {
        if (plugin == null) return;
        for (TaskEntry e : new ArrayList<>(tasksById.values())) {
            if (e.owner == plugin) {
                tasksById.remove(e.id);
                cancelEntry(e);
            }
        }
    }

    public void shutdown() {
        for (TaskEntry e : new ArrayList<>(tasksById.values())) {
            cancelEntry(e);
        }
        tasksById.clear();
        syncTasks.clear();
    }

    private void cancelEntry(TaskEntry e) {
        e.cancelled = true;
        syncTasks.remove(e);
        ScheduledFuture<?> f = e.future;
        if (f != null) {
            f.cancel(false);
        }
    }

    private BukkitTask wrapTask(TaskEntry e) {
        BukkitTask bt = Proxies.implement(BukkitTask.class, new Object() {
            public int getTaskId() { return e.id; }
            public Plugin getOwner() { return e.owner; }
            public boolean isSync() { return e.sync; }
            public boolean isCancelled() { return e.cancelled; }
            public void cancel() {
                tasksById.remove(e.id);
                cancelEntry(e);
            }
        });
        e.bukkitTask = bt;
        return bt;
    }
}
