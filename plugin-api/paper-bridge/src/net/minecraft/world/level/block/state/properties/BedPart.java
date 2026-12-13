package net.minecraft.world.level.block.state.properties;

/** Vanilla 26.3 `net.minecraft.world.level.block.state.properties.BedPart`. */
public enum BedPart {
    HEAD("head"),
    FOOT("foot");

    private final String name;

    BedPart(String name) {
        this.name = name;
    }

    public String getSerializedName() { return name; }

    @Override
    public String toString() { return name; }
}
