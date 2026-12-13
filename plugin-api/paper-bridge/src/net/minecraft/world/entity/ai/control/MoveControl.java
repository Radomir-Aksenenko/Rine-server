package net.minecraft.world.entity.ai.control;

import net.minecraft.world.entity.Mob;
import rine.paper.NativeBridge;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.control.MoveControl`. */
public class MoveControl {
    protected final Mob mob;
    protected double wantedX;
    protected double wantedY;
    protected double wantedZ;
    protected double speedModifier = 1.0;

    public MoveControl(Mob mob) {
        this.mob = mob;
    }

    public void setWantedPosition(double x, double y, double z, double speedModifier) {
        this.wantedX = x;
        this.wantedY = y;
        this.wantedZ = z;
        this.speedModifier = speedModifier;
        if (mob != null && mob.getId() != 0) {
            NativeBridge.pushAction("{\"action\":\"mob_control\",\"entity_id\":" + mob.getId()
                + ",\"move_to\":[" + x + "," + y + "," + z + "," + speedModifier + "]}");
        }
    }

    public void tick() {}
    public double getSpeedModifier() { return speedModifier; }
    public double getWantedX() { return wantedX; }
    public double getWantedY() { return wantedY; }
    public double getWantedZ() { return wantedZ; }
}
