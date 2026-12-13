package net.minecraft.world.entity.boss.enderdragon;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.level.Level;

public class EnderDragon extends Mob {
    public EnderDragon(EntityType<? extends EnderDragon> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public EnderDragon(Level level) { super((EntityType<? extends Mob>) (EntityType<?>) EntityTypes.byKey("minecraft:ender_dragon"), level); }
}
