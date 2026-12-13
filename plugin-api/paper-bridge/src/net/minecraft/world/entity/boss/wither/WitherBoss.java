package net.minecraft.world.entity.boss.wither;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.monster.Monster;
import net.minecraft.world.level.Level;

public class WitherBoss extends Monster {
    public WitherBoss(EntityType<? extends WitherBoss> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public WitherBoss(Level level) { super((EntityType<? extends Monster>) (EntityType<?>) EntityTypes.byKey("minecraft:wither"), level); }
}
