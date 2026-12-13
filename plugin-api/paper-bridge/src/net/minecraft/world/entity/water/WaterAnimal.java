package net.minecraft.world.entity.water;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.PathfinderMob;
import net.minecraft.world.level.Level;

public class WaterAnimal extends PathfinderMob {
    public WaterAnimal(EntityType<? extends WaterAnimal> type, Level level) {
        super(type, level);
    }
}
