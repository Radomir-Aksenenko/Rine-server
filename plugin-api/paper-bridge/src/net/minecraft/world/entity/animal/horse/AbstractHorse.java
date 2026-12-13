package net.minecraft.world.entity.animal.horse;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.animal.Animal;
import net.minecraft.world.level.Level;

public class AbstractHorse extends Animal {
    public AbstractHorse(EntityType<? extends AbstractHorse> type, Level level) {
        super(type, level);
    }
}
