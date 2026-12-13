package net.minecraft.world.entity.ai.navigation;

import net.minecraft.world.entity.Mob;
import net.minecraft.world.level.Level;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.navigation.GroundPathNavigation`. */
public class GroundPathNavigation extends PathNavigation {
    private boolean avoidSun = false;
    private boolean canOpenDoors = false;
    private boolean canPassDoors = true;

    public GroundPathNavigation(Mob mob, Level level) {
        super(mob, level);
    }

    public void setCanOpenDoors(boolean canOpenDoors) { this.canOpenDoors = canOpenDoors; }
    public boolean canOpenDoors() { return canOpenDoors; }
    public void setCanPassDoors(boolean canPassDoors) { this.canPassDoors = canPassDoors; }
    public boolean canPassDoors() { return canPassDoors; }
    public void setAvoidSun(boolean avoidSun) { this.avoidSun = avoidSun; }
    public boolean isAvoidSun() { return avoidSun; }
}
