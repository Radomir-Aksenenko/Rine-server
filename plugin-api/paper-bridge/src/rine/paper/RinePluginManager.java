package rine.paper;

import org.bukkit.event.Cancellable;
import org.bukkit.event.Event;
import org.bukkit.event.EventHandler;
import org.bukkit.event.EventPriority;
import org.bukkit.event.HandlerList;
import org.bukkit.event.Listener;
import org.bukkit.plugin.EventExecutor;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.PluginManager;
import org.bukkit.plugin.RegisteredListener;

import java.lang.reflect.Method;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Fast, direct Paper 26.3 `PluginManager` implementation:
 * registers `@EventHandler` methods directly onto each Event's real `HandlerList`
 * and dispatches `callEvent` in `EventPriority` order respecting `ignoreCancelled`.
 */
public final class RinePluginManager {
    private final Map<String, Plugin> plugins = new ConcurrentHashMap<>();
    private final PluginManager bukkitPm;

    public RinePluginManager() {
        this.bukkitPm = Proxies.implement(PluginManager.class, this);
    }

    public PluginManager asBukkit() {
        return bukkitPm;
    }

    public void addPlugin(Plugin plugin) {
        if (plugin != null && plugin.getName() != null) {
            plugins.put(plugin.getName().toLowerCase(), plugin);
        }
    }

    public void clear() {
        plugins.clear();
    }

    public Plugin getPlugin(String name) {
        return name == null ? null : plugins.get(name.toLowerCase());
    }

    public Plugin[] getPlugins() {
        return plugins.values().toArray(new Plugin[0]);
    }

    public boolean isPluginEnabled(String name) {
        return getPlugin(name) != null;
    }

    public boolean isPluginEnabled(Plugin plugin) {
        return plugin != null && plugins.containsValue(plugin);
    }

    public void registerEvents(Listener listener, Plugin plugin) {
        if (listener == null || plugin == null) return;
        for (Method m : listener.getClass().getDeclaredMethods()) {
            EventHandler eh = m.getAnnotation(EventHandler.class);
            if (eh == null || m.getParameterCount() != 1) continue;
            Class<?> param = m.getParameterTypes()[0];
            if (!Event.class.isAssignableFrom(param)) continue;
            m.setAccessible(true);
            try {
                Method getHl = param.getMethod("getHandlerList");
                HandlerList hl = (HandlerList) getHl.invoke(null);
                EventExecutor exec = (l, ev) -> {
                    if (param.isInstance(ev)) {
                        try {
                            m.invoke(l, ev);
                        } catch (Throwable t) {
                            rine.api.Log.error("event handler " + m.getName() + " threw", t);
                        }
                    }
                };
                hl.register(new RegisteredListener(listener, exec, eh.priority(), plugin, eh.ignoreCancelled()));
            } catch (Throwable t) {
                rine.api.Log.error("failed to register @EventHandler " + m.getName(), t);
            }
        }
    }

    public void callEvent(Event event) {
        if (event == null) return;
        RegisteredListener[] listeners = event.getHandlers().getRegisteredListeners();
        for (RegisteredListener rl : listeners) {
            if (event instanceof Cancellable c && c.isCancelled() && rl.isIgnoringCancelled()) {
                continue;
            }
            try {
                rl.callEvent(event);
            } catch (Throwable t) {
                rine.api.Log.error("listener threw for " + event.getEventName(), t);
            }
        }
    }
}
