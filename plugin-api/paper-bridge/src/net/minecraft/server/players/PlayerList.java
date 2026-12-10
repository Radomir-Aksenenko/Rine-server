package net.minecraft.server.players;

import net.minecraft.server.level.ServerPlayer;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;

/** Vanilla 26.3 `net.minecraft.server.players.PlayerList`. */
public class PlayerList {
    private final Map<UUID, ServerPlayer> byUuid = new ConcurrentHashMap<>();
    private final Map<String, ServerPlayer> byName = new ConcurrentHashMap<>();

    public void addPlayer(ServerPlayer sp) {
        if (sp == null) return;
        byUuid.put(sp.getUUID(), sp);
        byName.put(sp.getScoreboardName().toLowerCase(), sp);
    }

    public void removePlayer(ServerPlayer sp) {
        if (sp == null) return;
        byUuid.remove(sp.getUUID());
        byName.remove(sp.getScoreboardName().toLowerCase());
    }

    public List<ServerPlayer> getPlayers() {
        return Collections.unmodifiableList(new ArrayList<>(byUuid.values()));
    }

    public ServerPlayer getPlayer(UUID uuid) { return byUuid.get(uuid); }
    public ServerPlayer getPlayerByName(String name) { return name == null ? null : byName.get(name.toLowerCase()); }
    public int getPlayerCount() { return byUuid.size(); }
}
