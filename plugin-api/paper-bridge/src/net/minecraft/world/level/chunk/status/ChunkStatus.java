package net.minecraft.world.level.chunk.status;

/** Vanilla 26.3 `net.minecraft.world.level.chunk.status.ChunkStatus`. */
public final class ChunkStatus {
    public static final ChunkStatus EMPTY = new ChunkStatus("empty");
    public static final ChunkStatus STRUCTURE_STARTS = new ChunkStatus("structure_starts");
    public static final ChunkStatus BIOMES = new ChunkStatus("biomes");
    public static final ChunkStatus NOISE = new ChunkStatus("noise");
    public static final ChunkStatus SURFACE = new ChunkStatus("surface");
    public static final ChunkStatus FEATURES = new ChunkStatus("features");
    public static final ChunkStatus LIGHT = new ChunkStatus("light");
    public static final ChunkStatus FULL = new ChunkStatus("full");

    private final String name;
    private ChunkStatus(String name) { this.name = name; }
    public String getName() { return name; }
    @Override public String toString() { return name; }
}
