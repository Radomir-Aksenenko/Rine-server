package net.minecraft.world.entity.npc;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.Level;

public class WanderingTrader extends AbstractVillager {
    public WanderingTrader(EntityType<? extends WanderingTrader> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public WanderingTrader(Level level) { super((EntityType<? extends AbstractVillager>) (EntityType<?>) EntityTypes.byKey("minecraft:wandering_trader"), level); }
}
