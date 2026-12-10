package io.papermc.paper.event.player;

import net.kyori.adventure.text.Component;
import org.bukkit.entity.Player;
import org.bukkit.event.Cancellable;
import org.bukkit.event.Event;

/** Paper modern AsyncChatEvent backed by Adventure Component. */
public class AsyncChatEvent extends Event implements Cancellable {
    private final Player player;
    private Component message;
    private boolean cancelled;

    public AsyncChatEvent(Player player, Component message) {
        this.player = player;
        this.message = message;
    }

    public Player getPlayer() { return player; }
    public Component message() { return message; }
    public void message(Component message) { this.message = message; }
    @Override public boolean isCancelled() { return cancelled; }
    @Override public void setCancelled(boolean cancel) { this.cancelled = cancel; }
}
