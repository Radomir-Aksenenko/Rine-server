package net.minecraft.world.level.block;

/** Vanilla 26.3 `net.minecraft.world.level.block.ColorCollection`. */
public record ColorCollection<T>(
    T white, T orange, T magenta, T lightBlue, T yellow, T lime, T pink, T gray,
    T lightGray, T cyan, T purple, T blue, T brown, T green, T red, T black
) {}
