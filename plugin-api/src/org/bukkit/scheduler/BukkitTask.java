package org.bukkit.scheduler;

import org.bukkit.plugin.Plugin;
import java.util.concurrent.ScheduledFuture;

public class BukkitTask {
    private final int taskId;
    private final Plugin owner;
    private final ScheduledFuture<?> future;

    public BukkitTask(int taskId, Plugin owner, ScheduledFuture<?> future) {
        this.taskId = taskId;
        this.owner = owner;
        this.future = future;
    }

    public int getTaskId() { return taskId; }
    public Plugin getOwner() { return owner; }
    public boolean isCancelled() { return future.isCancelled(); }
    public void cancel() { future.cancel(false); }
}
