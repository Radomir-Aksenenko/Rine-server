package net.minecraft.world.entity.monster;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class CaveSpider extends Spider {
    public CaveSpider(EntityType<? extends CaveSpider> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public CaveSpider(Level level) { super((EntityType<? extends Spider>) (EntityType<?>) EntityTypes.byKey("minecraft:cave_spider"), level); }
}
