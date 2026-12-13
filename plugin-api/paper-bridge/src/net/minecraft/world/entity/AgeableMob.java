package net.minecraft.world.entity;

import net.minecraft.world.level.Level;

/** Vanilla 26.3 `net.minecraft.world.entity.AgeableMob`. */
public class AgeableMob extends PathfinderMob {
    protected int age;

    public AgeableMob(EntityType<? extends AgeableMob> type, Level level) {
        super(type, level);
    }

    public int getAge() { return age; }
    public void setAge(int age) { this.age = age; }
    public boolean isBaby() { return age < 0; }
    public void setBaby(boolean baby) { setAge(baby ? -24000 : 0); }
}
