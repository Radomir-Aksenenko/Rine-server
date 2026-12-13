package net.minecraft.world.entity.ai.goal;

import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.PathfinderMob;

import java.util.EnumSet;

public class AvoidEntityGoal<T extends LivingEntity> extends Goal {
    protected final PathfinderMob mob;
    protected final Class<T> avoidClass;
    protected final float maxDist;
    private final double walkSpeedModifier;

    public AvoidEntityGoal(PathfinderMob mob, Class<T> entityClassToAvoid, float maxDistance, double walkSpeedModifier, double sprintSpeedModifier) {
        this.mob = mob;
        this.avoidClass = entityClassToAvoid;
        this.maxDist = maxDistance;
        this.walkSpeedModifier = walkSpeedModifier;
        setFlags(EnumSet.of(Flag.MOVE));
    }

    @Override public boolean canUse() { return false; }
    @Override public String rineGoalKey() { return "avoid_entity"; }
    @Override public Double rineSpeedMod() { return walkSpeedModifier; }
}
