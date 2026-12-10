package org.bukkit.craftbukkit;

import net.minecraft.server.MinecraftServer;
import net.minecraft.server.players.PlayerList;
import org.bukkit.Server;
import org.bukkit.command.SimpleCommandMap;
import rine.paper.RineServer;

/**
 * Genuine `org.bukkit.craftbukkit.CraftServer` adapter.
 * Ensures `Bukkit.getServer().getClass().getPackage().getName()` is `"org.bukkit.craftbukkit"`
 * and exposes `getServer()` (`MinecraftServer`) and `getHandle()` (`PlayerList`).
 */
public class CraftServer extends CraftServerBase {
    private final RineServer rineServer;
    private final MinecraftServer console;

    public CraftServer(Server delegate, RineServer rineServer, MinecraftServer console) {
        super(delegate);
        this.rineServer = rineServer;
        this.console = console;
    }

    public MinecraftServer getServer() { return console; }
    public PlayerList getHandle() { return console.getPlayerList(); }

    @Override
    public SimpleCommandMap getCommandMap() {
        return rineServer.commandMapImpl();
    }
}
