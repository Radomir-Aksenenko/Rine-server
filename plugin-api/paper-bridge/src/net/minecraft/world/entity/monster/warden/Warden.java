package net.minecraft.world.entity.monster.warden;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.monster.Monster;
import net.minecraft.world.level.Level;

public class Warden extends Monster {
    public Warden(EntityType<? extends Warden> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Warden(Level level) { super((EntityType<? extends Monster>) (EntityType<?>) EntityTypes.byKey("minecraft:warden"), level); }
}
