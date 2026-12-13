package net.minecraft.world.entity;

import net.minecraft.network.syncher.EntityDataAccessor;
import net.minecraft.network.syncher.EntityDataSerializers;
import net.minecraft.network.syncher.SynchedEntityData;
import net.minecraft.world.level.Level;

/** Vanilla 26.3 `net.minecraft.world.entity.Mob`. */
public class Mob extends LivingEntity {
    private static final EntityDataAccessor<Byte> DATA_MOB_FLAGS_ID =
        SynchedEntityData.defineId(Mob.class, EntityDataSerializers.BYTE);

    public Mob(EntityType<? extends Mob> type, Level level) {
        super(type, level);
    }

    @Override
    protected void defineSynchedData() {
        super.defineSynchedData();
        entityData.define(DATA_MOB_FLAGS_ID, (byte) 0);
    }

    public boolean isNoAi() {
        return (entityData.get(DATA_MOB_FLAGS_ID) & 1) != 0;
    }

    public void setNoAi(boolean noAi) {
        byte flags = entityData.get(DATA_MOB_FLAGS_ID);
        entityData.set(DATA_MOB_FLAGS_ID, noAi ? (byte) (flags | 1) : (byte) (flags & ~1));
    }
}
