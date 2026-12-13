package net.minecraft.world.level.block;

/** Common Vanilla `net.minecraft.world.level.block.Blocks` constants for NMS plugins (FAWE, WorldEdit, GSit). */
public final class Blocks {
    public static final Block AIR = Block.byId("minecraft:air");
    public static final Block STONE = Block.byId("minecraft:stone");
    public static final Block DIRT = Block.byId("minecraft:dirt");
    public static final Block GRASS_BLOCK = Block.byId("minecraft:grass_block");
    public static final Block BEDROCK = Block.byId("minecraft:bedrock");
    public static final Block WATER = Block.byId("minecraft:water");
    public static final Block LAVA = Block.byId("minecraft:lava");
    public static final Block DIAMOND_BLOCK = Block.byId("minecraft:diamond_block");
    public static final Block EMERALD_BLOCK = Block.byId("minecraft:emerald_block");
    public static final Block GOLD_BLOCK = Block.byId("minecraft:gold_block");
    public static final Block IRON_BLOCK = Block.byId("minecraft:iron_block");
    public static final Block OAK_PLANKS = Block.byId("minecraft:oak_planks");
    public static final Block GLASS = Block.byId("minecraft:glass");

    public static final ColorCollection<Block> BED = new ColorCollection<>(
        Block.byId("minecraft:white_bed"),
        Block.byId("minecraft:orange_bed"),
        Block.byId("minecraft:magenta_bed"),
        Block.byId("minecraft:light_blue_bed"),
        Block.byId("minecraft:yellow_bed"),
        Block.byId("minecraft:lime_bed"),
        Block.byId("minecraft:pink_bed"),
        Block.byId("minecraft:gray_bed"),
        Block.byId("minecraft:light_gray_bed"),
        Block.byId("minecraft:cyan_bed"),
        Block.byId("minecraft:purple_bed"),
        Block.byId("minecraft:blue_bed"),
        Block.byId("minecraft:brown_bed"),
        Block.byId("minecraft:green_bed"),
        Block.byId("minecraft:red_bed"),
        Block.byId("minecraft:black_bed")
    );

    private Blocks() {}
}
