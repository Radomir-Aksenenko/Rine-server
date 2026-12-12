package rine.paper;

import org.bukkit.event.Cancellable;
import org.bukkit.event.Event;
import org.bukkit.event.EventHandler;
import org.bukkit.event.EventPriority;
import org.bukkit.event.HandlerList;
import org.bukkit.event.Listener;
import org.bukkit.permissions.Permission;
import org.bukkit.plugin.EventExecutor;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.PluginManager;
import org.bukkit.plugin.RegisteredListener;

import java.lang.reflect.Method;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Fast, direct Paper 26.3 `PluginManager` implementation:
 * registers `@EventHandler` methods directly onto each Event's real `HandlerList`
 * and dispatches `callEvent` in `EventPriority` order respecting `ignoreCancelled`.
 */
public final class RinePluginManager {
    private final Map<String, Plugin> plugins = new ConcurrentHashMap<>();
    private final Map<String, Permission> permissions = new ConcurrentHashMap<>();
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
        permissions.clear();
    }

    public void enablePlugin(Plugin plugin) {
        if (plugin != null) addPlugin(plugin);
    }

    public void disablePlugin(Plugin plugin) {
        if (plugin == null) return;
        plugins.remove(plugin.getName().toLowerCase());
        HandlerList.unregisterAll(plugin);
        try {
            plugin.onDisable();
        } catch (Throwable t) {
            rine.api.Log.error("disablePlugin threw for " + plugin.getName(), t);
        }
    }

    public Permission getPermission(String name) {
        return name == null ? null : permissions.get(name.toLowerCase());
    }

    public void addPermission(Permission perm) {
        if (perm != null && perm.getName() != null) {
            permissions.put(perm.getName().toLowerCase(), perm);
        }
    }

    public void removePermission(Permission perm) {
        if (perm != null && perm.getName() != null) {
            permissions.remove(perm.getName().toLowerCase());
        }
    }

    public void removePermission(String name) {
        if (name != null) permissions.remove(name.toLowerCase());
    }

    public Set<Permission> getPermissions() {
        return Collections.unmodifiableSet(new LinkedHashSet<>(permissions.values()));
    }

    public Set<Permission> getDefaultPermissions(boolean op) {
        Set<Permission> out = new LinkedHashSet<>();
        for (Permission p : permissions.values()) {
            if (p.getDefault().getValue(op)) out.add(p);
        }
        return out;
    }

    public void recalculatePermissionDefaults(Permission perm) {}
    public boolean useTimings() { return false; }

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
        Set<String> seen = new LinkedHashSet<>();
        for (Class<?> cls = listener.getClass(); cls != null && cls != Object.class; cls = cls.getSuperclass()) {
            for (Method m : cls.getDeclaredMethods()) {
                EventHandler eh = m.getAnnotation(EventHandler.class);
                if (eh == null || m.getParameterCount() != 1) continue;
                Class<?> param = m.getParameterTypes()[0];
                if (!Event.class.isAssignableFrom(param)) continue;
                String sig = m.getName() + "#" + param.getName();
                if (!seen.add(sig)) continue;
                m.setAccessible(true);
                EventExecutor exec = (l, ev) -> {
                    if (param.isInstance(ev)) {
                        try {
                            m.invoke(l, ev);
                        } catch (Throwable t) {
                            rine.api.Log.error("event handler " + m.getName() + " threw", t);
                        }
                    }
                };
                @SuppressWarnings("unchecked")
                Class<? extends Event> evCls = (Class<? extends Event>) param;
                registerEvent(evCls, listener, eh.priority(), exec, plugin, eh.ignoreCancelled());
            }
        }
    }

    public void registerEvent(
        Class<? extends Event> event,
        Listener listener,
        EventPriority priority,
        EventExecutor executor,
        Plugin plugin
    ) {
        registerEvent(event, listener, priority, executor, plugin, false);
    }

    public void registerEvent(
        Class<? extends Event> event,
        Listener listener,
        EventPriority priority,
        EventExecutor executor,
        Plugin plugin,
        boolean ignoreCancelled
    ) {
        if (event == null || listener == null || priority == null || executor == null || plugin == null) return;
        try {
            Method getHl = event.getMethod("getHandlerList");
            HandlerList hl = (HandlerList) getHl.invoke(null);
            hl.register(new RegisteredListener(listener, executor, priority, plugin, ignoreCancelled));
        } catch (Throwable t) {
            rine.api.Log.error("failed to register event " + event.getName(), t);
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
