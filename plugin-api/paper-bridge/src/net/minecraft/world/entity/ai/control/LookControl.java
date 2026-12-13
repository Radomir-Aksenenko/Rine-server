package net.minecraft.world.entity.ai.control;

import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.phys.Vec3;
import rine.paper.NativeBridge;
import rine.paper.RineJson;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.control.LookControl`. */
public class LookControl {
    protected final Mob mob;
    protected double wantedX;
    protected double wantedY;
    protected double wantedZ;

    public LookControl(Mob mob) {
        this.mob = mob;
    }

    public void setLookAt(Vec3 vec) {
        if (vec != null) setLookAt(vec.x, vec.y, vec.z);
    }

    public void setLookAt(Entity target) {
        if (target != null) setLookAt(target.getX(), target.getY() + 1.5, target.getZ());
    }

    public void setLookAt(Entity target, float deltaYaw, float deltaPitch) {
        setLookAt(target);
    }

    public void setLookAt(double x, double y, double z) {
        setLookAt(x, y, z, 30.0f, 30.0f);
    }

    public void setLookAt(double x, double y, double z, float deltaYaw, float deltaPitch) {
        this.wantedX = x;
        this.wantedY = y;
        this.wantedZ = z;
        if (mob != null && mob.getId() != 0) {
            NativeBridge.pushAction("{\"action\":\"mob_control\",\"entity_id\":" + mob.getId()
                + ",\"look_at\":[" + x + "," + y + "," + z + "]}");
        }
    }

    public void tick() {}
    public double getWantedX() { return wantedX; }
    public double getWantedY() { return wantedY; }
    public double getWantedZ() { return wantedZ; }
}
