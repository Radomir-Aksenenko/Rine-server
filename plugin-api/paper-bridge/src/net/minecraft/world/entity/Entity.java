package net.minecraft.world.entity;

import com.google.common.collect.ImmutableList;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.network.chat.Component;
import net.minecraft.network.syncher.EntityDataAccessor;
import net.minecraft.network.syncher.EntityDataSerializers;
import net.minecraft.network.syncher.SynchedEntityData;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.entity.EntityAccess;
import net.minecraft.world.level.gameevent.GameEvent;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;
import org.bukkit.craftbukkit.entity.CraftEntity;
import rine.paper.RineEntity;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Optional;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicInteger;

/** Vanilla 26.3 `net.minecraft.world.entity.Entity` base for Citizens, GSit, & NMS plugins. */
public class Entity implements EntityAccess {
    private static final AtomicInteger ENTITY_COUNTER = new AtomicInteger(100_000);

    protected static final EntityDataAccessor<Byte> DATA_SHARED_FLAGS_ID =
        SynchedEntityData.defineId(Entity.class, EntityDataSerializers.BYTE);
    private static final EntityDataAccessor<Integer> DATA_AIR_SUPPLY_ID =
        SynchedEntityData.defineId(Entity.class, EntityDataSerializers.INT);
    private static final EntityDataAccessor<Optional<Component>> DATA_CUSTOM_NAME =
        SynchedEntityData.defineId(Entity.class, EntityDataSerializers.OPTIONAL_COMPONENT);
    private static final EntityDataAccessor<Boolean> DATA_CUSTOM_NAME_VISIBLE =
        SynchedEntityData.defineId(Entity.class, EntityDataSerializers.BOOLEAN);
    private static final EntityDataAccessor<Boolean> DATA_SILENT =
        SynchedEntityData.defineId(Entity.class, EntityDataSerializers.BOOLEAN);
    private static final EntityDataAccessor<Boolean> DATA_NO_GRAVITY =
        SynchedEntityData.defineId(Entity.class, EntityDataSerializers.BOOLEAN);
    protected static final EntityDataAccessor<Pose> DATA_POSE =
        SynchedEntityData.defineId(Entity.class, EntityDataSerializers.POSE);
    public static final EntityDataAccessor<Integer> DATA_TICKS_FROZEN =
        SynchedEntityData.defineId(Entity.class, EntityDataSerializers.INT);

    private static final int FLAG_INVISIBLE = 5;
    private static final int FLAG_GLOWING = 6;

    private int id;
    protected UUID uuid;
    protected Level level;
    protected EntityType<?> type;
    protected double x, y, z;
    protected float yRot, xRot, yHeadRot;
    public float yRotO, xRotO;
    protected boolean onGround = true;
    protected boolean removed = false;
    protected boolean invulnerable = false;
    public boolean persist = true;
    public boolean valid = false;

    // MUST remain the ONLY declared field of exact type `Entity.class` (reflected by GSit PlayerSitEntity).
    private Entity vehicle;
    public ImmutableList<Entity> passengers = ImmutableList.of();
    protected final SynchedEntityData entityData = new SynchedEntityData();
    private AABB bb = new AABB(-0.3, 0.0, -0.3, 0.3, 1.8, 0.3);
    protected Vec3 deltaMovement = Vec3.ZERO;
    private final Set<String> tags = ConcurrentHashMap.newKeySet();
    private volatile CraftEntity bukkitEntity;

    public Entity(EntityType<?> type, Level level) {
        this(type, ENTITY_COUNTER.incrementAndGet(), UUID.randomUUID(), level);
    }

    public Entity(Level level) {
        this(EntityTypes.ARMOR_STAND, ENTITY_COUNTER.incrementAndGet(), UUID.randomUUID(), level);
    }

    public Entity(ServerLevel level) {
        this(EntityTypes.ARMOR_STAND, ENTITY_COUNTER.incrementAndGet(), UUID.randomUUID(), level);
    }

    public Entity(int id, UUID uuid, Level level) {
        this(EntityTypes.ARMOR_STAND, id, uuid, level);
    }

    public Entity(int id, UUID uuid, ServerLevel level) {
        this(EntityTypes.ARMOR_STAND, id, uuid, level);
    }

    public Entity(EntityType<?> type, int id, UUID uuid, Level level) {
        this.type = type != null ? type : EntityTypes.ARMOR_STAND;
        this.id = id;
        this.uuid = uuid != null ? uuid : UUID.randomUUID();
        this.level = level;
        defineSynchedData();
    }

    protected void defineSynchedData() {
        entityData.define(DATA_SHARED_FLAGS_ID, (byte) 0);
        entityData.define(DATA_AIR_SUPPLY_ID, 300);
        entityData.define(DATA_CUSTOM_NAME, Optional.empty());
        entityData.define(DATA_CUSTOM_NAME_VISIBLE, false);
        entityData.define(DATA_SILENT, false);
        entityData.define(DATA_NO_GRAVITY, false);
        entityData.define(DATA_POSE, Pose.STANDING);
        entityData.define(DATA_TICKS_FROZEN, 0);
    }

    public static int nextEntityId() { return ENTITY_COUNTER.incrementAndGet(); }

    @Override public int getId() { return id; }
    public void setId(int id) { this.id = id; }
    @Override public UUID getUUID() { return uuid; }
    public Level level() { return level; }
    public EntityType<?> getType() { return type; }
    public String getTypeKey() { return type.getKey(); }
    public double getX() { return x; }
    public double getY() { return y; }
    public double getZ() { return z; }
    public float getYRot() { return yRot; }
    public float getXRot() { return xRot; }
    public float getYHeadRot() { return yHeadRot; }
    public boolean onGround() { return onGround; }
    @Override public boolean isRemoved() { return removed; }
    public boolean isAlive() { return !removed; }

    public SynchedEntityData getEntityData() { return entityData; }
    @Override public AABB getBoundingBox() { return bb; }
    public void setBoundingBox(AABB bb) { if (bb != null) this.bb = bb; }

    public Vec3 getDeltaMovement() { return deltaMovement; }
    public void setDeltaMovement(Vec3 deltaMovement) {
        this.deltaMovement = deltaMovement != null ? deltaMovement : Vec3.ZERO;
    }

    public void setPos(double x, double y, double z) {
        setPosRaw(x, y, z);
    }

    public void setPosRaw(double x, double y, double z) {
        this.x = x;
        this.y = y;
        this.z = z;
        float hw = type.getWidth() * 0.5f;
        this.bb = new AABB(x - hw, y, z - hw, x + hw, y + type.getHeight(), z + hw);
    }

    public void setRot(float yRot, float xRot) {
        this.yRot = yRot % 360.0f;
        this.xRot = xRot % 360.0f;
    }

    public void absSnapTo(double x, double y, double z, float yRot, float xRot) {
        setPosRaw(x, y, z);
        this.yRotO = this.yRot = yRot % 360.0f;
        this.xRotO = this.xRot = Math.max(-90.0f, Math.min(90.0f, xRot)) % 360.0f;
    }

    public void snapTo(double x, double y, double z, float yRot, float xRot) {
        absSnapTo(x, y, z, yRot, xRot);
    }

    public void setYRot(float yRot) { this.yRot = yRot; }
    public void setXRot(float xRot) { this.xRot = xRot; }
    public void setYHeadRot(float yHeadRot) { this.yHeadRot = yHeadRot; }
    public void setOnGround(boolean onGround) { this.onGround = onGround; }

    protected boolean getSharedFlag(int flag) {
        return (entityData.get(DATA_SHARED_FLAGS_ID) & (1 << flag)) != 0;
    }

    protected void setSharedFlag(int flag, boolean set) {
        byte b = entityData.get(DATA_SHARED_FLAGS_ID);
        if (set) {
            entityData.set(DATA_SHARED_FLAGS_ID, (byte) (b | (1 << flag)));
        } else {
            entityData.set(DATA_SHARED_FLAGS_ID, (byte) (b & ~(1 << flag)));
        }
    }

    public boolean isInvisible() { return getSharedFlag(FLAG_INVISIBLE); }
    public void setInvisible(boolean invisible) { setSharedFlag(FLAG_INVISIBLE, invisible); }
    public boolean hasGlowingTag() { return getSharedFlag(FLAG_GLOWING); }
    public void setGlowingTag(boolean glowing) { setSharedFlag(FLAG_GLOWING, glowing); }
    public void setNoGravity(boolean noGravity) { entityData.set(DATA_NO_GRAVITY, noGravity); }
    public boolean isNoGravity() { return entityData.get(DATA_NO_GRAVITY); }
    public void setSilent(boolean silent) { entityData.set(DATA_SILENT, silent); }
    public boolean isSilent() { return entityData.get(DATA_SILENT); }
    public void setInvulnerable(boolean invulnerable) { this.invulnerable = invulnerable; }
    public void setPermanentlyInvulnerable(boolean invulnerable) { this.invulnerable = invulnerable; }
    public boolean isInvulnerable() { return invulnerable; }

    public Pose getPose() { return entityData.get(DATA_POSE); }
    public void setPose(Pose pose) { entityData.set(DATA_POSE, pose != null ? pose : Pose.STANDING); }

    public boolean addTag(String tag) { return tag != null && tags.add(tag); }
    public Set<String> getTags() { return Collections.unmodifiableSet(tags); }

    public boolean startRiding(Entity entityToRide, boolean force, boolean sendEventAndTriggers) {
        if (entityToRide == null || entityToRide == this || entityToRide == this.vehicle) return false;
        for (Entity cur = entityToRide; cur.vehicle != null; cur = cur.vehicle) {
            if (cur.vehicle == this) return false;
        }
        if (this.vehicle != null) {
            stopRiding(sendEventAndTriggers);
        }
        this.vehicle = entityToRide;
        entityToRide.addPassenger(this);
        if (sendEventAndTriggers) {
            entityToRide.gameEvent(GameEvent.ENTITY_MOUNT, this);
        }
        return true;
    }

    public void stopRiding() {
        stopRiding(true);
    }

    public void stopRiding(boolean sendEventAndTriggers) {
        Entity old = this.vehicle;
        if (old != null) {
            this.vehicle = null;
            old.removePassenger(this);
            if (sendEventAndTriggers) {
                old.gameEvent(GameEvent.ENTITY_DISMOUNT, this);
            }
        }
    }

    protected void addPassenger(Entity passenger) {
        if (passenger == null || passengers.contains(passenger)) return;
        List<Entity> next = new ArrayList<>(passengers);
        next.add(passenger);
        passengers = ImmutableList.copyOf(next);
    }

    protected void removePassenger(Entity passenger) {
        if (passenger == null || !passengers.contains(passenger)) return;
        List<Entity> next = new ArrayList<>(passengers);
        next.remove(passenger);
        passengers = ImmutableList.copyOf(next);
    }

    public Entity getVehicle() { return vehicle; }
    public List<Entity> getPassengers() { return passengers; }
    public Entity getFirstPassenger() { return passengers.isEmpty() ? null : passengers.get(0); }

    public void gameEvent(Holder<GameEvent> event, Entity entity) {}

    public void tick() {}
    public void move(MoverType type, Vec3 movement) {
        setPosRaw(x + movement.x, y + movement.y, z + movement.z);
    }
    protected void handlePortal() {}
    public boolean isAffectedByFluids() { return true; }
    public boolean dismountsUnderwater() { return true; }
    public boolean isInWater() { return false; }

    public void discard() {
        this.removed = true;
        this.valid = false;
        stopRiding(false);
    }

    public CraftEntity getBukkitEntity() {
        return getOrCreateBukkitEntity(() -> {
            org.bukkit.entity.Entity delegate = createRineDelegate();
            return new CraftEntity(delegate, this);
        });
    }

    protected final CraftEntity getOrCreateBukkitEntity(java.util.function.Supplier<CraftEntity> factory) {
        CraftEntity ce = this.bukkitEntity;
        if (ce == null) {
            synchronized (this) {
                ce = this.bukkitEntity;
                if (ce == null) {
                    ce = factory.get();
                    this.bukkitEntity = ce;
                }
            }
        }
        return ce;
    }

    protected final org.bukkit.entity.Entity createRineDelegate() {
        return RineEntity.createDelegate(
            getId(),
            getUUID(),
            getTypeKey(),
            level != null ? level.getWorld() : null
        );
    }

    /** Shared Bukkit proxy delegate combining RineEntity capabilities with live NMS Entity state. */
    public class EntityBukkitDelegate {
        protected final org.bukkit.entity.Entity base;

        public EntityBukkitDelegate(org.bukkit.entity.Entity base) {
            this.base = base;
        }

        public int getEntityId() { return Entity.this.getId(); }
        public UUID getUniqueId() { return Entity.this.getUUID(); }
        public org.bukkit.entity.EntityType getType() { return base.getType(); }
        public org.bukkit.Server getServer() { return base.getServer(); }
        public io.papermc.paper.threadedregions.scheduler.EntityScheduler getScheduler() { return base.getScheduler(); }
        public org.bukkit.World getWorld() {
            return level != null ? level.getWorld() : base.getWorld();
        }
        public org.bukkit.Location getLocation() {
            return new org.bukkit.Location(getWorld(), getX(), getY(), getZ(), getYRot(), getXRot());
        }
        public org.bukkit.Location getLocation(org.bukkit.Location loc) {
            if (loc == null) return null;
            loc.setWorld(getWorld());
            loc.setX(getX());
            loc.setY(getY());
            loc.setZ(getZ());
            loc.setYaw(getYRot());
            loc.setPitch(getXRot());
            return loc;
        }
        public boolean teleport(org.bukkit.Location loc) {
            if (loc == null) return false;
            absSnapTo(loc.getX(), loc.getY(), loc.getZ(), loc.getYaw(), loc.getPitch());
            return base.teleport(loc);
        }
        public boolean isDead() { return !isAlive(); }
        public boolean isValid() { return valid && !isRemoved(); }
        public void remove() {
            discard();
            base.remove();
        }
        public String getName() { return base.getName(); }
        public String getCustomName() { return base.getCustomName(); }
        public void setCustomName(String name) { base.setCustomName(name); }
        public boolean isCustomNameVisible() { return base.isCustomNameVisible(); }
        public void setCustomNameVisible(boolean flag) { base.setCustomNameVisible(flag); }
        public boolean isInvisible() { return Entity.this.isInvisible(); }
        public void setInvisible(boolean invisible) {
            Entity.this.setInvisible(invisible);
            base.setInvisible(invisible);
        }
        public boolean hasGravity() { return !isNoGravity(); }
        public void setGravity(boolean gravity) {
            setNoGravity(!gravity);
            base.setGravity(gravity);
        }
        public boolean isInvulnerable() { return Entity.this.isInvulnerable(); }
        public void setInvulnerable(boolean invulnerable) {
            Entity.this.setInvulnerable(invulnerable);
            base.setInvulnerable(invulnerable);
        }
        public boolean isSilent() { return Entity.this.isSilent(); }
        public void setSilent(boolean silent) {
            Entity.this.setSilent(silent);
            base.setSilent(silent);
        }
        public boolean isPersistent() { return Entity.this.persist; }
        public void setPersistent(boolean persistent) {
            Entity.this.persist = persistent;
            base.setPersistent(persistent);
        }
        public org.bukkit.util.Vector getVelocity() { return base.getVelocity(); }
        public void setVelocity(org.bukkit.util.Vector v) { base.setVelocity(v); }
        public org.bukkit.util.BoundingBox getBoundingBox() {
            return new org.bukkit.util.BoundingBox(bb.minX, bb.minY, bb.minZ, bb.maxX, bb.maxY, bb.maxZ);
        }
        public double getWidth() { return type.getWidth(); }
        public double getHeight() { return type.getHeight(); }
        public org.bukkit.persistence.PersistentDataContainer getPersistentDataContainer() { return base.getPersistentDataContainer(); }
        public Set<String> getScoreboardTags() { return base.getScoreboardTags(); }
        public boolean addScoreboardTag(String tag) { return base.addScoreboardTag(tag); }
        public boolean removeScoreboardTag(String tag) { return base.removeScoreboardTag(tag); }
        public void setMetadata(String key, org.bukkit.metadata.MetadataValue val) { base.setMetadata(key, val); }
        public List<org.bukkit.metadata.MetadataValue> getMetadata(String key) { return base.getMetadata(key); }
        public boolean hasMetadata(String key) { return base.hasMetadata(key); }
        public void removeMetadata(String key, org.bukkit.plugin.Plugin plugin) { base.removeMetadata(key, plugin); }
        public List<org.bukkit.entity.Entity> getPassengers() { return base.getPassengers(); }
        public boolean addPassenger(org.bukkit.entity.Entity p) { return base.addPassenger(p); }
        public boolean removePassenger(org.bukkit.entity.Entity p) { return base.removePassenger(p); }
        public boolean eject() { return base.eject(); }
        public boolean isInsideVehicle() { return base.isInsideVehicle(); }
        public org.bukkit.entity.Entity getVehicle() { return base.getVehicle(); }
        public boolean leaveVehicle() { return base.leaveVehicle(); }
    }

    @Override
    public BlockPos blockPosition() {
        return new BlockPos((int) Math.floor(x), (int) Math.floor(y), (int) Math.floor(z));
    }
}
