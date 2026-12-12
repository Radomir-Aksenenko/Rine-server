package rine.paper;

import org.bukkit.entity.Player;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.messaging.Messenger;
import org.bukkit.plugin.messaging.PluginMessageListener;
import org.bukkit.plugin.messaging.PluginMessageListenerRegistration;

import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Full Bukkit/Paper `Messenger` implementation for plugin messaging channels
 * (Simple Voice Chat, Plasmo Voice, BungeeCord/Velocity bridges, WorldEdit CUI).
 */
public final class RineMessenger {
    private final Messenger bukkitMessenger;
    private final Map<String, Set<PluginMessageListenerRegistration>> incomingByChannel = new ConcurrentHashMap<>();
    private final Map<Plugin, Set<PluginMessageListenerRegistration>> incomingByPlugin = new ConcurrentHashMap<>();
    private final Map<String, Set<Plugin>> outgoingByChannel = new ConcurrentHashMap<>();
    private final Map<Plugin, Set<String>> outgoingByPlugin = new ConcurrentHashMap<>();

    public RineMessenger() {
        this.bukkitMessenger = Proxies.implement(Messenger.class, this);
    }

    public Messenger asBukkit() {
        return bukkitMessenger;
    }

    public static String normalizeChannel(String channel) {
        if (channel == null) return null;
        if ("BungeeCord".equalsIgnoreCase(channel)) return "bungeecord:main";
        return channel;
    }

    private static java.util.List<String> channelVariants(String channel) {
        if (channel == null) return Collections.emptyList();
        if ("BungeeCord".equalsIgnoreCase(channel) || "bungeecord:main".equalsIgnoreCase(channel)) {
            return java.util.List.of("BungeeCord", "bungeecord:main");
        }
        return java.util.List.of(channel);
    }

    public boolean isReservedChannel(String channel) {
        return "minecraft:register".equals(channel) || "minecraft:unregister".equals(channel)
            || "REGISTER".equals(channel) || "UNREGISTER".equals(channel);
    }

    public void registerOutgoingPluginChannel(Plugin plugin, String channel) {
        if (plugin == null || channel == null || channel.isEmpty()) return;
        for (String ch : channelVariants(channel)) {
            outgoingByChannel.computeIfAbsent(ch, k -> ConcurrentHashMap.newKeySet()).add(plugin);
            outgoingByPlugin.computeIfAbsent(plugin, k -> ConcurrentHashMap.newKeySet()).add(ch);
        }
    }

    public void unregisterOutgoingPluginChannel(Plugin plugin, String channel) {
        if (plugin == null || channel == null) return;
        Set<Plugin> ps = outgoingByChannel.get(channel);
        if (ps != null) ps.remove(plugin);
        Set<String> cs = outgoingByPlugin.get(plugin);
        if (cs != null) cs.remove(channel);
    }

    public void unregisterOutgoingPluginChannel(Plugin plugin) {
        if (plugin == null) return;
        Set<String> cs = outgoingByPlugin.remove(plugin);
        if (cs != null) {
            for (String ch : cs) {
                Set<Plugin> ps = outgoingByChannel.get(ch);
                if (ps != null) ps.remove(plugin);
            }
        }
    }

    public PluginMessageListenerRegistration registerIncomingPluginChannel(
        Plugin plugin,
        String channel,
        PluginMessageListener listener
    ) {
        if (plugin == null || channel == null || listener == null) {
            throw new IllegalArgumentException("plugin, channel, and listener must be non-null");
        }
        PluginMessageListenerRegistration reg =
            new PluginMessageListenerRegistration(bukkitMessenger, plugin, channel, listener);
        incomingByChannel.computeIfAbsent(channel, k -> ConcurrentHashMap.newKeySet()).add(reg);
        incomingByPlugin.computeIfAbsent(plugin, k -> ConcurrentHashMap.newKeySet()).add(reg);
        return reg;
    }

    public void unregisterIncomingPluginChannel(Plugin plugin, String channel, PluginMessageListener listener) {
        if (plugin == null || channel == null || listener == null) return;
        Set<PluginMessageListenerRegistration> regs = incomingByChannel.get(channel);
        if (regs != null) {
            regs.removeIf(r -> r.getPlugin().equals(plugin) && r.getListener().equals(listener));
        }
        Set<PluginMessageListenerRegistration> pRegs = incomingByPlugin.get(plugin);
        if (pRegs != null) {
            pRegs.removeIf(r -> r.getChannel().equals(channel) && r.getListener().equals(listener));
        }
    }

    public void unregisterIncomingPluginChannel(Plugin plugin, String channel) {
        if (plugin == null || channel == null) return;
        Set<PluginMessageListenerRegistration> regs = incomingByChannel.get(channel);
        if (regs != null) regs.removeIf(r -> r.getPlugin().equals(plugin));
        Set<PluginMessageListenerRegistration> pRegs = incomingByPlugin.get(plugin);
        if (pRegs != null) pRegs.removeIf(r -> r.getChannel().equals(channel));
    }

    public void unregisterIncomingPluginChannel(Plugin plugin) {
        if (plugin == null) return;
        Set<PluginMessageListenerRegistration> pRegs = incomingByPlugin.remove(plugin);
        if (pRegs != null) {
            for (PluginMessageListenerRegistration r : pRegs) {
                Set<PluginMessageListenerRegistration> regs = incomingByChannel.get(r.getChannel());
                if (regs != null) regs.remove(r);
            }
        }
    }

    public Set<String> getOutgoingChannels() {
        return Collections.unmodifiableSet(new LinkedHashSet<>(outgoingByChannel.keySet()));
    }

    public Set<String> getOutgoingChannels(Plugin plugin) {
        Set<String> s = outgoingByPlugin.get(plugin);
        return s == null ? Collections.emptySet() : Collections.unmodifiableSet(new LinkedHashSet<>(s));
    }

    public Set<String> getIncomingChannels() {
        return Collections.unmodifiableSet(new LinkedHashSet<>(incomingByChannel.keySet()));
    }

    public Set<String> getIncomingChannels(Plugin plugin) {
        Set<PluginMessageListenerRegistration> regs = incomingByPlugin.get(plugin);
        if (regs == null || regs.isEmpty()) return Collections.emptySet();
        Set<String> out = new LinkedHashSet<>();
        for (PluginMessageListenerRegistration r : regs) out.add(r.getChannel());
        return Collections.unmodifiableSet(out);
    }

    public Set<PluginMessageListenerRegistration> getIncomingChannelRegistrations(Plugin plugin) {
        Set<PluginMessageListenerRegistration> regs = incomingByPlugin.get(plugin);
        return regs == null ? Collections.emptySet() : Collections.unmodifiableSet(new LinkedHashSet<>(regs));
    }

    public Set<PluginMessageListenerRegistration> getIncomingChannelRegistrations(String channel) {
        Set<PluginMessageListenerRegistration> regs = incomingByChannel.get(channel);
        return regs == null ? Collections.emptySet() : Collections.unmodifiableSet(new LinkedHashSet<>(regs));
    }

    public Set<PluginMessageListenerRegistration> getIncomingChannelRegistrations(Plugin plugin, String channel) {
        Set<PluginMessageListenerRegistration> regs = incomingByChannel.get(channel);
        if (regs == null || regs.isEmpty()) return Collections.emptySet();
        Set<PluginMessageListenerRegistration> out = new LinkedHashSet<>();
        for (PluginMessageListenerRegistration r : regs) {
            if (r.getPlugin().equals(plugin)) out.add(r);
        }
        return Collections.unmodifiableSet(out);
    }

    public boolean isRegistrationValid(PluginMessageListenerRegistration reg) {
        if (reg == null) return false;
        Set<PluginMessageListenerRegistration> regs = incomingByChannel.get(reg.getChannel());
        return regs != null && regs.contains(reg);
    }

    public boolean isIncomingChannelRegistered(Plugin plugin, String channel) {
        return !getIncomingChannelRegistrations(plugin, channel).isEmpty();
    }

    public boolean isOutgoingChannelRegistered(Plugin plugin, String channel) {
        Set<String> cs = outgoingByPlugin.get(plugin);
        return cs != null && cs.contains(channel);
    }

    public void dispatchIncomingMessage(Player source, String channel, byte[] message) {
        if (source == null || channel == null || message == null) return;
        for (String variant : channelVariants(channel)) {
            Set<PluginMessageListenerRegistration> regs = incomingByChannel.get(variant);
            if (regs == null || regs.isEmpty()) continue;
            for (PluginMessageListenerRegistration r : regs) {
                try {
                    r.getListener().onPluginMessageReceived(variant, source, message);
                } catch (Throwable t) {
                    rine.api.Log.error("plugin message listener threw on channel " + variant, t);
                }
            }
        }
    }

    public void clear() {
        incomingByChannel.clear();
        incomingByPlugin.clear();
        outgoingByChannel.clear();
        outgoingByPlugin.clear();
    }
}
