package org.bukkit;

import org.bukkit.block.Block;

public class World {
    private final String name;
    private long time;
    private boolean storm;
    private boolean thundering;

    public World(String name) { this.name = name; }
    public String getName() { return name; }
    public long getTime() { return time; }
    public void setTime(long time) { this.time = time; }
    public boolean hasStorm() { return storm; }
    public void setStorm(boolean storm) { this.storm = storm; }
    public boolean isThundering() { return thundering; }
    public void setThundering(boolean thundering) { this.thundering = thundering; }
    public Block getBlockAt(int x, int y, int z) { return new Block(x, y, z, "minecraft:air"); }
    public Chunk getChunkAt(int x, int z) { return new Chunk(this, x, z); }
}
