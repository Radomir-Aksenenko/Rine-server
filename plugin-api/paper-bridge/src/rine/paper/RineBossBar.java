package rine.paper;

import net.kyori.adventure.text.Component;
import org.bukkit.NamespacedKey;
import org.bukkit.boss.BarColor;
import org.bukkit.boss.BarFlag;
import org.bukkit.boss.BarStyle;
import org.bukkit.boss.BossBar;
import org.bukkit.boss.KeyedBossBar;
import org.bukkit.entity.Player;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArraySet;

/**
 * Bukkit `BossBar` / `KeyedBossBar` wired directly to Rust's `show_boss_bar` / `hide_boss_bar` actions.
 */
public final class RineBossBar {
    private final String id;
    private final NamespacedKey key;
    private volatile String title;
    private volatile BarColor color;
    private volatile BarStyle style;
    private volatile double progress = 1.0;
    private volatile boolean visible = true;
    private final Set<BarFlag> flags = new CopyOnWriteArraySet<>();
    private final Set<Player> viewers = ConcurrentHashMap.newKeySet();
    private final KeyedBossBar bukkitBar;

    public RineBossBar(NamespacedKey key, String title, BarColor color, BarStyle style, BarFlag... initialFlags) {
        this.key = key;
        this.id = key != null ? key.toString() : UUID.randomUUID().toString();
        this.title = title == null ? "" : title;
        this.color = color != null ? color : BarColor.PURPLE;
        this.style = style != null ? style : BarStyle.SOLID;
        if (initialFlags != null) {
            Collections.addAll(this.flags, initialFlags);
        }
        this.bukkitBar = Proxies.implement(KeyedBossBar.class, this);
    }

    public KeyedBossBar asBukkit() { return bukkitBar; }
    public NamespacedKey getKey() { return key; }
    public String getTitle() { return title; }
    public void setTitle(String title) { this.title = title == null ? "" : title; syncAll(); }
    public BarColor getColor() { return color; }
    public void setColor(BarColor color) { if (color != null) { this.color = color; syncAll(); } }
    public BarStyle getStyle() { return style; }
    public void setStyle(BarStyle style) { if (style != null) { this.style = style; syncAll(); } }
    public void addFlag(BarFlag flag) { if (flag != null) flags.add(flag); }
    public void removeFlag(BarFlag flag) { if (flag != null) flags.remove(flag); }
    public boolean hasFlag(BarFlag flag) { return flag != null && flags.contains(flag); }
    public double getProgress() { return progress; }
    public void setProgress(double progress) { this.progress = Math.max(0.0, Math.min(1.0, progress)); syncAll(); }
    public boolean isVisible() { return visible; }

    public void setVisible(boolean visible) {
        if (this.visible == visible) return;
        this.visible = visible;
        if (visible) {
            syncAll();
        } else {
            for (Player p : viewers) sendHide(p.getName());
        }
    }

    public void addPlayer(Player player) {
        if (player == null) return;
        viewers.add(player);
        if (visible) sendShow(player.getName());
    }

    public void removePlayer(Player player) {
        if (player == null) return;
        if (viewers.remove(player)) {
            sendHide(player.getName());
        }
    }

    public void removeAll() {
        for (Player p : new ArrayList<>(viewers)) {
            sendHide(p.getName());
        }
        viewers.clear();
    }

    public List<Player> getPlayers() {
        return Collections.unmodifiableList(new ArrayList<>(viewers));
    }

    private void syncAll() {
        if (!visible) return;
        for (Player p : viewers) sendShow(p.getName());
    }

    private void sendShow(String playerName) {
        NativeBridge.pushAction(RineJson.action("show_boss_bar",
            "player", playerName,
            "id", id,
            "title_json", RineJson.componentToJson(Component.text(title)),
            "progress", (float) progress,
            "color", color.name().toLowerCase(),
            "style", style.name().toLowerCase()));
    }

    private void sendHide(String playerName) {
        NativeBridge.pushAction(RineJson.action("hide_boss_bar",
            "player", playerName,
            "id", id));
    }
}
