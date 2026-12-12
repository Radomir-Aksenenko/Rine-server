package rine.paper;

import org.bukkit.event.Cancellable;
import org.bukkit.event.Event;
import org.bukkit.event.EventHandler;
import org.bukkit.event.EventPriority;
import org.bukkit.event.HandlerList;
import org.bukkit.event.Listener;
import org.bukkit.permissions.Permissible;
import org.bukkit.permissions.Permission;
import org.bukkit.permissions.PermissionDefault;
import org.bukkit.plugin.EventExecutor;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.PluginManager;
import org.bukkit.plugin.RegisteredListener;

import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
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
    private final Map<String, Plugin> providesAliases = new ConcurrentHashMap<>();
    private final Map<String, Permission> permissions = new ConcurrentHashMap<>();
    private final Map<Boolean, Set<Permission>> defaultPerms = new ConcurrentHashMap<>();
    private final Map<String, Set<Permissible>> permSubs = new ConcurrentHashMap<>();
    private final Map<Boolean, Set<Permissible>> defSubs = new ConcurrentHashMap<>();
    private final PluginManager bukkitPm;

    public RinePluginManager() {
        this.defaultPerms.put(Boolean.TRUE, ConcurrentHashMap.newKeySet());
        this.defaultPerms.put(Boolean.FALSE, ConcurrentHashMap.newKeySet());
        this.defSubs.put(Boolean.TRUE, ConcurrentHashMap.newKeySet());
        this.defSubs.put(Boolean.FALSE, ConcurrentHashMap.newKeySet());
        this.bukkitPm = Proxies.implement(PluginManager.class, this);
    }

    public PluginManager asBukkit() {
        return bukkitPm;
    }

    public void addPlugin(Plugin plugin) {
        if (plugin != null && plugin.getName() != null) {
            plugins.put(plugin.getName().toLowerCase(), plugin);
            try {
                var meta = plugin.getPluginMeta();
                if (meta != null && meta.getProvidedPlugins() != null) {
                    for (String alias : meta.getProvidedPlugins()) {
                        if (alias != null && !alias.isBlank()) {
                            providesAliases.putIfAbsent(alias.toLowerCase(), plugin);
                        }
                    }
                }
            } catch (Throwable ignored) {}
        }
    }

    public void clear() {
        plugins.clear();
        providesAliases.clear();
        clearPermissions();
    }

    public void enablePlugin(Plugin plugin) {
        if (plugin != null) addPlugin(plugin);
    }

    public void disablePlugin(Plugin plugin) {
        if (plugin == null) return;
        plugins.remove(plugin.getName().toLowerCase());
        providesAliases.values().removeIf(p -> p == plugin);
        HandlerList.unregisterAll(plugin);
        if (plugin instanceof org.bukkit.plugin.java.JavaPlugin jp) {
            if (jp.isEnabled()) {
                try {
                    jp.setEnabled(false);
                } catch (Throwable t) {
                    rine.api.Log.error("disablePlugin threw for " + plugin.getName(), t);
                }
            }
        } else {
            try {
                plugin.onDisable();
            } catch (Throwable t) {
                rine.api.Log.error("disablePlugin threw for " + plugin.getName(), t);
            }
        }
    }

    public Permission getPermission(String name) {
        return name == null ? null : permissions.get(name.toLowerCase(Locale.ROOT));
    }

    public void addPermission(Permission perm) {
        addPermission(perm, true);
    }

    public void addPermission(Permission perm, boolean dirty) {
        if (perm == null || perm.getName() == null) return;
        String name = perm.getName().toLowerCase(Locale.ROOT);
        if (permissions.containsKey(name)) {
            throw new IllegalArgumentException("The permission " + name + " is already defined!");
        }
        permissions.put(name, perm);
        calculatePermissionDefault(perm, dirty);
    }

    public void addPermissions(List<Permission> perms) {
        if (perms == null || perms.isEmpty()) return;
        for (Permission perm : perms) {
            addPermission(perm, false);
        }
        dirtyPermissibles();
    }

    private void calculatePermissionDefault(Permission perm, boolean dirty) {
        PermissionDefault def = perm.getDefault();
        if (def == PermissionDefault.OP || def == PermissionDefault.TRUE) {
            defaultPerms.get(Boolean.TRUE).add(perm);
            if (dirty) dirtyPermissibles(true);
        }
        if (def == PermissionDefault.NOT_OP || def == PermissionDefault.TRUE) {
            defaultPerms.get(Boolean.FALSE).add(perm);
            if (dirty) dirtyPermissibles(false);
        }
    }

    public void dirtyPermissibles() {
        dirtyPermissibles(true);
        dirtyPermissibles(false);
    }

    private void dirtyPermissibles(boolean op) {
        Set<Permissible> subs = defSubs.get(op);
        if (subs == null || subs.isEmpty()) return;
        for (Permissible p : new ArrayList<>(subs)) {
            p.recalculatePermissions();
        }
    }

    public void removePermission(Permission perm) {
        if (perm != null) {
            removePermission(perm.getName());
        }
    }

    public void removePermission(String name) {
        if (name == null) return;
        Permission removed = permissions.remove(name.toLowerCase(Locale.ROOT));
        if (removed != null) {
            defaultPerms.get(Boolean.TRUE).remove(removed);
            defaultPerms.get(Boolean.FALSE).remove(removed);
        }
    }

    public Set<Permission> getPermissions() {
        return Collections.unmodifiableSet(new LinkedHashSet<>(permissions.values()));
    }

    public Set<Permission> getDefaultPermissions(boolean op) {
        Set<Permission> set = defaultPerms.get(op);
        return set == null ? Collections.emptySet() : Collections.unmodifiableSet(new LinkedHashSet<>(set));
    }

    public void recalculatePermissionDefaults(Permission perm) {
        if (perm != null && perm.getName() != null && permissions.containsKey(perm.getName().toLowerCase(Locale.ROOT))) {
            defaultPerms.get(Boolean.TRUE).remove(perm);
            defaultPerms.get(Boolean.FALSE).remove(perm);
            calculatePermissionDefault(perm, true);
        }
    }

    public void subscribeToPermission(String permission, Permissible permissible) {
        if (permission == null || permissible == null) return;
        permSubs.computeIfAbsent(permission.toLowerCase(Locale.ROOT), k -> ConcurrentHashMap.newKeySet()).add(permissible);
    }

    public void unsubscribeFromPermission(String permission, Permissible permissible) {
        if (permission == null || permissible == null) return;
        String key = permission.toLowerCase(Locale.ROOT);
        Set<Permissible> subs = permSubs.get(key);
        if (subs != null) {
            subs.remove(permissible);
            if (subs.isEmpty()) permSubs.remove(key, subs);
        }
    }

    public Set<Permissible> getPermissionSubscriptions(String permission) {
        if (permission == null) return Collections.emptySet();
        Set<Permissible> subs = permSubs.get(permission.toLowerCase(Locale.ROOT));
        return subs == null ? Collections.emptySet() : Collections.unmodifiableSet(new LinkedHashSet<>(subs));
    }

    public void subscribeToDefaultPerms(boolean op, Permissible permissible) {
        if (permissible != null) {
            defSubs.get(op).add(permissible);
        }
    }

    public void unsubscribeFromDefaultPerms(boolean op, Permissible permissible) {
        if (permissible != null) {
            defSubs.get(op).remove(permissible);
        }
    }

    public Set<Permissible> getDefaultPermSubscriptions(boolean op) {
        Set<Permissible> subs = defSubs.get(op);
        return subs == null ? Collections.emptySet() : Collections.unmodifiableSet(new LinkedHashSet<>(subs));
    }

    public void clearPermissions() {
        permissions.clear();
        defaultPerms.get(Boolean.TRUE).clear();
        defaultPerms.get(Boolean.FALSE).clear();
    }

    public boolean useTimings() { return false; }

    public Plugin getPlugin(String name) {
        if (name == null) return null;
        String key = name.toLowerCase();
        Plugin p = plugins.get(key);
        return p != null ? p : providesAliases.get(key);
    }

    public Plugin[] getPlugins() {
        return plugins.values().toArray(new Plugin[0]);
    }

    public boolean isPluginEnabled(String name) {
        Plugin p = getPlugin(name);
        return p != null && p.isEnabled();
    }

    public boolean isPluginEnabled(Plugin plugin) {
        return plugin != null && plugin.isEnabled() && plugins.containsValue(plugin);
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
            Method getHl = null;
            for (Class<?> c = event; c != null && Event.class.isAssignableFrom(c); c = c.getSuperclass()) {
                try {
                    getHl = c.getDeclaredMethod("getHandlerList");
                    break;
                } catch (NoSuchMethodException ignored) {}
            }
            if (getHl == null) {
                rine.api.Log.error("event class " + event.getName() + " has no getHandlerList()", null);
                return;
            }
            getHl.setAccessible(true);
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
