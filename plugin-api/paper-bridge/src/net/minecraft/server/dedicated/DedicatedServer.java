package net.minecraft.server.dedicated;

import net.minecraft.server.MinecraftServer;
import rine.paper.RineServer;

/** Vanilla 26.3 `net.minecraft.server.dedicated.DedicatedServer`. */
public class DedicatedServer extends MinecraftServer {
    public DedicatedServer(RineServer rineServer) {
        super(rineServer);
    }
}
