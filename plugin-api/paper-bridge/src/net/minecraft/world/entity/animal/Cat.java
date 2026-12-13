package net.minecraft.world.entity.animal;

import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.TamableAnimal;
import net.minecraft.world.entity.ai.goal.*;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.level.Level;

public class Cat extends TamableAnimal {
    public Cat(EntityType<? extends Cat> type, Level level) { super(type, level); }
    @SuppressWarnings("unchecked")
    public Cat(Level level) { super((EntityType<? extends TamableAnimal>) (EntityType<?>) EntityTypes.byKey("minecraft:cat"), level); }

    @Override
    protected void registerGoals() {
        goalSelector.addGoal(1, new FloatGoal(this));
        goalSelector.addGoal(2, new SitWhenOrderedToGoal(this));
        goalSelector.addGoal(7, new FollowOwnerGoal(this, 1.0, 10.0f, 5.0f));
        goalSelector.addGoal(11, new WaterAvoidingRandomStrollGoal(this, 0.8));
        goalSelector.addGoal(12, new LookAtPlayerGoal(this, Player.class, 10.0f));
    }
}
