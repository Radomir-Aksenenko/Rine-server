package net.minecraft.world.level.dimension;

/** Vanilla 26.3 `net.minecraft.world.level.dimension.DimensionType`. */
public class DimensionType {
    public static final DimensionType OVERWORLD = new DimensionType(-64, 384, 384, true, false);
    public static final DimensionType NETHER = new DimensionType(0, 256, 128, false, true);
    public static final DimensionType END = new DimensionType(0, 256, 256, false, false);

    private final int minY;
    private final int height;
    private final int logicalHeight;
    private final boolean hasSkyLight;
    private final boolean ultraWarm;

    public DimensionType(int minY, int height, int logicalHeight, boolean hasSkyLight, boolean ultraWarm) {
        this.minY = minY;
        this.height = height;
        this.logicalHeight = logicalHeight;
        this.hasSkyLight = hasSkyLight;
        this.ultraWarm = ultraWarm;
    }

    public int minY() { return minY; }
    public int height() { return height; }
    public int logicalHeight() { return logicalHeight; }
    public boolean hasSkyLight() { return hasSkyLight; }
    public boolean ultraWarm() { return ultraWarm; }
}
