package net.minecraft.world.entity.animal;

import net.minecraft.world.entity.AgeableMob;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.level.Level;

/** Vanilla 26.3 `net.minecraft.world.entity.animal.Animal`. */
public class Animal extends AgeableMob {
    public Animal(EntityType<? extends Animal> type, Level level) {
        super(type, level);
    }
}
