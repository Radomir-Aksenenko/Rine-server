package net.minecraft.world.entity.ai.control;

import net.minecraft.world.entity.Mob;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.control.BodyRotationControl`. */
public class BodyRotationControl {
    private final Mob mob;

    public BodyRotationControl(Mob mob) {
        this.mob = mob;
    }

    public void clientTick() {}
}
