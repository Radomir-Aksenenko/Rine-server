package net.minecraft.core;

/** Vanilla 26.3 `net.minecraft.core.QuartPos`. */
public final class QuartPos {
    public static final int BITS = 2;
    public static final int SIZE = 4;
    public static final int MASK = 3;

    private QuartPos() {}

    public static int fromBlock(int value) { return value >> BITS; }
    public static int quartLocal(int value) { return value & MASK; }
    public static int toBlock(int value) { return value << BITS; }
    public static int fromSection(int value) { return value << BITS; }
    public static int toSection(int value) { return value >> BITS; }
}
