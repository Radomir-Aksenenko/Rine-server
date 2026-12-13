package net.minecraft.world.level;

/** Vanilla 26.3 `net.minecraft.world.level.LightLayer`. */
public enum LightLayer {
    SKY(15),
    BLOCK(0);

    public final int surrounding;

    LightLayer(int surrounding) {
        this.surrounding = surrounding;
    }
}
