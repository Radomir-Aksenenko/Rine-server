package net.minecraft.world.entity.ai.sensing;

import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.Mob;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.sensing.Sensing`. */
public class Sensing {
    private final Mob mob;

    public Sensing(Mob mob) {
        this.mob = mob;
    }

    public void tick() {}

    public boolean hasLineOfSight(Entity entity) {
        return entity != null && !entity.isRemoved();
    }
}
