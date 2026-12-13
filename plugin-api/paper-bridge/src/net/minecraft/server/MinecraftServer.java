package net.minecraft.server;

import net.minecraft.core.RegistryAccess;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.network.ServerConnectionListener;
import net.minecraft.server.players.PlayerList;
import rine.paper.RineServer;
import rine.paper.RineWorld;

import java.util.Collection;
import java.util.Collections;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Vanilla 26.3 `net.minecraft.server.MinecraftServer` singleton adapter.
 * Exposes `getServer()`, `getPlayerList()`, `getConnection()`, `getAllLevels()`, `overworld()`, `getTickCount()`.
 */
public class MinecraftServer {
    private static volatile MinecraftServer INSTANCE;

    private final RineServer rineServer;
    private final PlayerList playerList = new PlayerList();
    private final ServerConnectionListener connection = new ServerConnectionListener();
    private final Map<String, ServerLevel> levels = new ConcurrentHashMap<>();
    private volatile int tickCount = 0;

    public MinecraftServer(RineServer rineServer) {
        this.rineServer = rineServer;
        INSTANCE = this;
    }

    public static MinecraftServer getServer() {
        if (INSTANCE == null) {
            RineServer.initIfNeeded();
        }
        return INSTANCE;
    }

    public PlayerList getPlayerList() { return playerList; }
    public ServerConnectionListener getConnection() { return connection; }
    public int getTickCount() { return tickCount; }
    public void setTickCount(int tick) { this.tickCount = tick; }
    public String getServerVersion() { return "26.3"; }
    public int getProtocolVersion() { return 777; }
    public boolean isDebugging() { return false; }
    public RegistryAccess.Frozen registryAccess() { return RegistryAccess.EMPTY; }

    public ServerLevel getOrCreateLevel(RineWorld world) {
        return levels.computeIfAbsent(world.getDimKey(), k -> new ServerLevel(this, world));
    }

    public ServerLevel overworld() {
        return getOrCreateLevel(rineServer.worldForDim("minecraft:overworld"));
    }

    public Collection<ServerLevel> getAllLevels() {
        return Collections.unmodifiableCollection(levels.values());
    }

    public void tickEntities() {
        for (ServerLevel level : levels.values()) {
            level.tickEntities();
        }
    }

    public void clearPluginState() {
        connection.clearPluginHandlers();
        for (ServerLevel lvl : levels.values()) {
            lvl.clearPluginState();
        }
    }
}
