package org.bukkit;

public class Chunk {
    private final World world;
    private final int x;
    private final int z;

    public Chunk(World world, int x, int z) {
        this.world = world;
        this.x = x;
        this.z = z;
    }

    public World getWorld() { return world; }
    public int getX() { return x; }
    public int getZ() { return z; }
    public boolean isLoaded() { return true; }
}
