package net.minecraft.core;

import io.netty.buffer.ByteBuf;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;

/** Vanilla 26.3 `net.minecraft.core.Direction`. */
public enum Direction {
    DOWN(0, 1, -1, "down", 0, -1, 0),
    UP(1, 0, -1, "up", 0, 1, 0),
    NORTH(2, 3, 2, "north", 0, 0, -1),
    SOUTH(3, 2, 0, "south", 0, 0, 1),
    WEST(4, 5, 1, "west", -1, 0, 0),
    EAST(5, 4, 3, "east", 1, 0, 0);

    private static final Direction[] BY_3D_DATA = {DOWN, UP, NORTH, SOUTH, WEST, EAST};
    public static final StreamCodec<ByteBuf, Direction> STREAM_CODEC = StreamCodec.of(
        (buf, dir) -> new FriendlyByteBuf(buf).writeVarInt(dir.data3d),
        buf -> from3DDataValue(new FriendlyByteBuf(buf).readVarInt())
    );

    private final int data3d;
    private final int oppositeIndex;
    private final int data2d;
    private final String name;
    private final int stepX;
    private final int stepY;
    private final int stepZ;

    Direction(int data3d, int oppositeIndex, int data2d, String name, int stepX, int stepY, int stepZ) {
        this.data3d = data3d;
        this.oppositeIndex = oppositeIndex;
        this.data2d = data2d;
        this.name = name;
        this.stepX = stepX;
        this.stepY = stepY;
        this.stepZ = stepZ;
    }

    public int get3DDataValue() { return data3d; }
    public int get2DDataValue() { return data2d; }
    public Direction getOpposite() { return BY_3D_DATA[oppositeIndex]; }
    public static Direction from3DDataValue(int data) {
        return BY_3D_DATA[Math.floorMod(data, BY_3D_DATA.length)];
    }
    public int getStepX() { return stepX; }
    public int getStepY() { return stepY; }
    public int getStepZ() { return stepZ; }
    public String getName() { return name; }
    public String getSerializedName() { return name; }
}
