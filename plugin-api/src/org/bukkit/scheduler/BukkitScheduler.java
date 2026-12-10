package org.bukkit.scheduler;

import org.bukkit.plugin.Plugin;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

public class BukkitScheduler {
    private final ScheduledExecutorService exec = Executors.newSingleThreadScheduledExecutor(r -> {
        Thread t = new Thread(r, "rine-bukkit-scheduler");
        t.setDaemon(true);
        return t;
    });
    private final AtomicInteger nextId = new AtomicInteger(1);

    public BukkitTask runTask(Plugin plugin, Runnable task) {
        return runTaskLater(plugin, task, 0L);
    }

    public BukkitTask runTaskLater(Plugin plugin, Runnable task, long delayTicks) {
        int id = nextId.getAndIncrement();
        ScheduledFuture<?> f = exec.schedule(task, Math.max(0L, delayTicks) * 50L, TimeUnit.MILLISECONDS);
        return new BukkitTask(id, plugin, f);
    }

    public BukkitTask runTaskTimer(Plugin plugin, Runnable task, long delayTicks, long periodTicks) {
        int id = nextId.getAndIncrement();
        long p = Math.max(1L, periodTicks) * 50L;
        ScheduledFuture<?> f = exec.scheduleAtFixedRate(task, Math.max(0L, delayTicks) * 50L, p, TimeUnit.MILLISECONDS);
        return new BukkitTask(id, plugin, f);
    }
}
