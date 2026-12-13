package net.minecraft.world.entity.ambient;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.level.Level;

public class AmbientCreature extends Mob {
    public AmbientCreature(EntityType<? extends AmbientCreature> type, Level level) {
        super(type, level);
    }
}
