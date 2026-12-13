package net.minecraft.world.entity.decoration;

import net.minecraft.core.Rotations;
import net.minecraft.network.syncher.EntityDataAccessor;
import net.minecraft.network.syncher.EntityDataSerializers;
import net.minecraft.network.syncher.SynchedEntityData;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.level.Level;
import org.bukkit.craftbukkit.entity.CraftArmorStand;
import rine.paper.Proxies;

/** Vanilla 26.3 `net.minecraft.world.entity.decoration.ArmorStand`. */
public class ArmorStand extends LivingEntity {
    public static final int CLIENT_FLAG_SMALL = 1;
    public static final int CLIENT_FLAG_SHOW_ARMS = 4;
    public static final int CLIENT_FLAG_NO_BASEPLATE = 8;
    public static final int CLIENT_FLAG_MARKER = 16;

    public static final EntityDataAccessor<Byte> DATA_CLIENT_FLAGS =
        SynchedEntityData.defineId(ArmorStand.class, EntityDataSerializers.BYTE);
    public static final EntityDataAccessor<Rotations> DATA_HEAD_POSE =
        SynchedEntityData.defineId(ArmorStand.class, EntityDataSerializers.ROTATIONS);
    public static final EntityDataAccessor<Rotations> DATA_BODY_POSE =
        SynchedEntityData.defineId(ArmorStand.class, EntityDataSerializers.ROTATIONS);
    public static final EntityDataAccessor<Rotations> DATA_LEFT_ARM_POSE =
        SynchedEntityData.defineId(ArmorStand.class, EntityDataSerializers.ROTATIONS);
    public static final EntityDataAccessor<Rotations> DATA_RIGHT_ARM_POSE =
        SynchedEntityData.defineId(ArmorStand.class, EntityDataSerializers.ROTATIONS);
    public static final EntityDataAccessor<Rotations> DATA_LEFT_LEG_POSE =
        SynchedEntityData.defineId(ArmorStand.class, EntityDataSerializers.ROTATIONS);
    public static final EntityDataAccessor<Rotations> DATA_RIGHT_LEG_POSE =
        SynchedEntityData.defineId(ArmorStand.class, EntityDataSerializers.ROTATIONS);

    public ArmorStand(EntityType<? extends ArmorStand> type, Level level) {
        super(type, level);
    }

    public ArmorStand(Level level, double x, double y, double z) {
        this(EntityTypes.ARMOR_STAND, level);
        setPos(x, y, z);
    }

    @Override
    protected void defineSynchedData() {
        super.defineSynchedData();
        entityData.define(DATA_CLIENT_FLAGS, (byte) 0);
        entityData.define(DATA_HEAD_POSE, new Rotations(0, 0, 0));
        entityData.define(DATA_BODY_POSE, new Rotations(0, 0, 0));
        entityData.define(DATA_LEFT_ARM_POSE, new Rotations(-10, 0, -10));
        entityData.define(DATA_RIGHT_ARM_POSE, new Rotations(-15, 0, 10));
        entityData.define(DATA_LEFT_LEG_POSE, new Rotations(-1, 0, -1));
        entityData.define(DATA_RIGHT_LEG_POSE, new Rotations(1, 0, 1));
    }

    private void setBit(int mask, boolean value) {
        byte cur = entityData.get(DATA_CLIENT_FLAGS);
        entityData.set(DATA_CLIENT_FLAGS, value ? (byte) (cur | mask) : (byte) (cur & ~mask));
    }

    public void setSmall(boolean small) { setBit(CLIENT_FLAG_SMALL, small); }
    public boolean isSmall() { return (entityData.get(DATA_CLIENT_FLAGS) & CLIENT_FLAG_SMALL) != 0; }
    public void setShowArms(boolean showArms) { setBit(CLIENT_FLAG_SHOW_ARMS, showArms); }
    public boolean isShowArms() { return (entityData.get(DATA_CLIENT_FLAGS) & CLIENT_FLAG_SHOW_ARMS) != 0; }
    public void setNoBasePlate(boolean noBasePlate) { setBit(CLIENT_FLAG_NO_BASEPLATE, noBasePlate); }
    public boolean isNoBasePlate() { return (entityData.get(DATA_CLIENT_FLAGS) & CLIENT_FLAG_NO_BASEPLATE) != 0; }
    public void setMarker(boolean marker) { setBit(CLIENT_FLAG_MARKER, marker); }
    public boolean isMarker() { return (entityData.get(DATA_CLIENT_FLAGS) & CLIENT_FLAG_MARKER) != 0; }

    @Override
    public CraftArmorStand getBukkitEntity() {
        return (CraftArmorStand) getOrCreateBukkitEntity(() -> {
            org.bukkit.entity.ArmorStand proxy = Proxies.implement(
                org.bukkit.entity.ArmorStand.class,
                new ArmorStandBukkitDelegate(createRineDelegate())
            );
            return new CraftArmorStand(proxy, this);
        });
    }

    public class ArmorStandBukkitDelegate extends LivingBukkitDelegate {
        public ArmorStandBukkitDelegate(org.bukkit.entity.Entity base) {
            super(base);
        }

        public boolean isSmall() { return ArmorStand.this.isSmall(); }
        public void setSmall(boolean small) { ArmorStand.this.setSmall(small); }
        public boolean isMarker() { return ArmorStand.this.isMarker(); }
        public void setMarker(boolean marker) { ArmorStand.this.setMarker(marker); }
        public boolean hasArms() { return ArmorStand.this.isShowArms(); }
        public void setArms(boolean arms) { ArmorStand.this.setShowArms(arms); }
        public boolean hasBasePlate() { return !ArmorStand.this.isNoBasePlate(); }
        public void setBasePlate(boolean basePlate) { ArmorStand.this.setNoBasePlate(!basePlate); }
        public boolean isVisible() { return !ArmorStand.this.isInvisible(); }
        public void setVisible(boolean visible) { ArmorStand.this.setInvisible(!visible); }
    }
}
