package rine.paper;

import org.bukkit.plugin.Plugin;
import org.bukkit.scheduler.BukkitScheduler;
import org.bukkit.scheduler.BukkitTask;

import java.util.Iterator;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * High-performance BukkitScheduler: sync tasks execute on the plugin thread in tick order
 * (and via a 50ms fallback timer if no ServerTick events arrive), async tasks run on a daemon pool.
 */
public final class RineScheduler {
    private static final class TaskEntry {
        final int id;
        final Plugin owner;
        final Runnable runnable;
        final boolean sync;
        final long periodTicks;
        long nextTick;
        volatile boolean cancelled;

        TaskEntry(int id, Plugin owner, Runnable runnable, boolean sync, long nextTick, long periodTicks) {
            this.id = id;
            this.owner = owner;
            this.runnable = runnable;
            this.sync = sync;
            this.nextTick = nextTick;
            this.periodTicks = periodTicks;
        }
    }

    private final AtomicInteger nextId = new AtomicInteger(1);
    private final List<TaskEntry> syncTasks = new CopyOnWriteArrayList<>();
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
                continue;
            }
            if (currentTick >= e.nextTick) {
                try {
                    e.runnable.run();
                } catch (Throwable t) {
                    rine.api.Log.error("scheduled task " + e.id + " threw", t);
                }
                if (e.periodTicks > 0 && !e.cancelled) {
                    e.nextTick = currentTick + e.periodTicks;
                } else {
                    e.cancelled = true;
                    syncTasks.remove(e);
                }
            }
        }
    }

    public BukkitTask runTask(Plugin plugin, Runnable task) {
        return runTaskLater(plugin, task, 0L);
    }

    public BukkitTask runTaskLater(Plugin plugin, Runnable task, long delay) {
        int id = nextId.getAndIncrement();
        long d = Math.max(0L, delay);
        TaskEntry entry = new TaskEntry(id, plugin, task, true, currentTick + d, -1L);
        syncTasks.add(entry);
        // Also schedule a wall-clock fallback so tests without ServerTick events still run tasks promptly.
        asyncPool.schedule(() -> {
            if (!entry.cancelled) {
                entry.cancelled = true;
                syncTasks.remove(entry);
                try {
                    task.run();
                } catch (Throwable t) {
                    rine.api.Log.error("scheduled task " + id + " threw", t);
                }
            }
        }, Math.max(1L, d) * 50L, TimeUnit.MILLISECONDS);
        return wrapTask(entry);
    }

    public BukkitTask runTaskTimer(Plugin plugin, Runnable task, long delay, long period) {
        int id = nextId.getAndIncrement();
        TaskEntry entry = new TaskEntry(id, plugin, task, true, currentTick + Math.max(0L, delay), Math.max(1L, period));
        syncTasks.add(entry);
        return wrapTask(entry);
    }

    public BukkitTask runTaskAsynchronously(Plugin plugin, Runnable task) {
        return runTaskLaterAsynchronously(plugin, task, 0L);
    }

    public BukkitTask runTaskLaterAsynchronously(Plugin plugin, Runnable task, long delay) {
        int id = nextId.getAndIncrement();
        TaskEntry entry = new TaskEntry(id, plugin, task, false, 0, -1);
        asyncPool.schedule(() -> {
            if (!entry.cancelled) {
                try { task.run(); } catch (Throwable t) { rine.api.Log.error("async task " + id + " threw", t); }
            }
        }, Math.max(0L, delay) * 50L, TimeUnit.MILLISECONDS);
        return wrapTask(entry);
    }

    public BukkitTask runTaskTimerAsynchronously(Plugin plugin, Runnable task, long delay, long period) {
        int id = nextId.getAndIncrement();
        TaskEntry entry = new TaskEntry(id, plugin, task, false, 0, period);
        asyncPool.scheduleAtFixedRate(() -> {
            if (!entry.cancelled) {
                try { task.run(); } catch (Throwable t) { rine.api.Log.error("async timer " + id + " threw", t); }
            }
        }, Math.max(0L, delay) * 50L, Math.max(1L, period) * 50L, TimeUnit.MILLISECONDS);
        return wrapTask(entry);
    }

    public void cancelTask(int taskId) {
        for (TaskEntry e : syncTasks) {
            if (e.id == taskId) {
                e.cancelled = true;
                syncTasks.remove(e);
            }
        }
    }

    public void cancelTasks(Plugin plugin) {
        for (TaskEntry e : syncTasks) {
            if (e.owner == plugin) {
                e.cancelled = true;
                syncTasks.remove(e);
            }
        }
    }

    public void shutdown() {
        syncTasks.clear();
    }

    private BukkitTask wrapTask(TaskEntry e) {
        return Proxies.implement(BukkitTask.class, new Object() {
            public int getTaskId() { return e.id; }
            public Plugin getOwner() { return e.owner; }
            public boolean isSync() { return e.sync; }
            public boolean isCancelled() { return e.cancelled; }
            public void cancel() { e.cancelled = true; syncTasks.remove(e); }
        });
    }
}
