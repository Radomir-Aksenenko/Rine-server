package rine.paper;

import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.decoration.ArmorStand;
import net.minecraft.world.entity.monster.*;
import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.craftbukkit.entity.*;
import org.bukkit.entity.Ageable;
import org.bukkit.entity.Animals;
import org.bukkit.entity.AreaEffectCloud;
import org.bukkit.entity.Creature;
import org.bukkit.entity.Creeper;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Mob;
import org.bukkit.entity.Monster;
import org.bukkit.entity.Pose;
import org.bukkit.entity.Projectile;
import org.bukkit.entity.Shulker;
import org.bukkit.entity.Skeleton;
import org.bukkit.entity.Villager;
import org.bukkit.entity.Zombie;
import org.bukkit.metadata.MetadataValue;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.plugin.Plugin;
import org.bukkit.projectiles.ProjectileSource;
import org.bukkit.util.BoundingBox;
import org.bukkit.util.Vector;

import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;

/**
 * Entity / LivingEntity / Monster / Projectile hierarchy proxy for Rine plugins.
 */
public final class RineEntity {
    private static final Set<EntityType> MONSTER_TYPES = Set.of(
        EntityType.ZOMBIE, EntityType.SKELETON, EntityType.CREEPER, EntityType.SPIDER,
        EntityType.CAVE_SPIDER, EntityType.ENDERMAN, EntityType.BLAZE, EntityType.WITCH,
        EntityType.WITHER_SKELETON, EntityType.STRAY, EntityType.HUSK, EntityType.DROWNED,
        EntityType.PHANTOM, EntityType.PILLAGER, EntityType.VINDICATOR, EntityType.EVOKER,
        EntityType.RAVAGER, EntityType.VEX, EntityType.PIGLIN_BRUTE, EntityType.WARDEN,
        EntityType.BREEZE, EntityType.BOGGED, EntityType.GUARDIAN, EntityType.ELDER_GUARDIAN,
        EntityType.SILVERFISH, EntityType.ENDERMITE, EntityType.ZOMBIFIED_PIGLIN, EntityType.ZOGLIN,
        EntityType.WITHER
    );

    private static final Set<EntityType> PROJECTILE_TYPES = Set.of(
        EntityType.ARROW, EntityType.SPECTRAL_ARROW, EntityType.TRIDENT, EntityType.SNOWBALL,
        EntityType.EGG, EntityType.ENDER_PEARL, EntityType.FIREBALL, EntityType.SMALL_FIREBALL,
        EntityType.DRAGON_FIREBALL, EntityType.WITHER_SKULL, EntityType.SHULKER_BULLET,
        EntityType.LLAMA_SPIT, EntityType.WIND_CHARGE, EntityType.BREEZE_WIND_CHARGE,
        EntityType.EXPERIENCE_BOTTLE, EntityType.FISHING_BOBBER
    );

    private static final Set<EntityType> NON_LIVING_TYPES = Set.of(
        EntityType.ITEM, EntityType.EXPERIENCE_ORB, EntityType.TNT, EntityType.FALLING_BLOCK,
        EntityType.END_CRYSTAL, EntityType.LIGHTNING_BOLT, EntityType.MINECART,
        EntityType.CHEST_MINECART, EntityType.FURNACE_MINECART, EntityType.TNT_MINECART,
        EntityType.HOPPER_MINECART, EntityType.PAINTING, EntityType.ITEM_FRAME,
        EntityType.GLOW_ITEM_FRAME, EntityType.AREA_EFFECT_CLOUD, EntityType.LEASH_KNOT,
        EntityType.EYE_OF_ENDER, EntityType.FIREWORK_ROCKET
    );

    private final RineWorld world;
    private final int entityId;
    private final UUID uuid;
    private final EntityType type;
    private final String rawName;
    private double x, y, z;
    private double health = 20.0;
    private double maxHealth = 20.0;
    private Vector velocity = new Vector(0, 0, 0);
    private boolean dead = false;
    private boolean gravity = true;
    private boolean invisible = false;
    private boolean invulnerable = false;
    private boolean silent = false;
    private boolean persistent = true;
    private String customName = null;
    private boolean customNameVisible = false;
    private Entity vehicle = null;
    private final List<Entity> passengers = new CopyOnWriteArrayList<>();
    private ProjectileSource shooter;
    private final RinePersistentDataContainer pdc = new RinePersistentDataContainer();
    private final Set<String> scoreboardTags = ConcurrentHashMap.newKeySet();
    private final Map<String, List<MetadataValue>> metadata = new ConcurrentHashMap<>();
    private final io.papermc.paper.threadedregions.scheduler.EntityScheduler entityScheduler;
    private final Entity rawProxy;
    private final Entity bukkitEntity;

    private RineEntity(RineWorld world, int entityId, UUID explicitUuid, EntityType type, String rawName, double x, double y, double z) {
        this.world = world;
        this.entityId = entityId;
        this.uuid = explicitUuid != null
            ? explicitUuid
            : UUID.nameUUIDFromBytes(("rine:entity:" + entityId + ":" + rawName).getBytes(StandardCharsets.UTF_8));
        this.type = type != null ? type : EntityType.UNKNOWN;
        this.rawName = rawName != null ? rawName : this.type.name().toLowerCase();
        this.x = x;
        this.y = y;
        this.z = z;
        this.entityScheduler = RineServer.get().paperSchedulersImpl().entityScheduler(() -> !dead);
        Class<? extends Entity> iface = classify(this.type);
        this.rawProxy = Proxies.implement(iface, this);
        this.bukkitEntity = wrapCraftEntity(world, entityId, this.uuid, this.rawName, this.type, x, y, z, this.rawProxy);
    }

    private static Class<? extends Entity> classify(EntityType type) {
        if (type == EntityType.ZOMBIE || type == EntityType.HUSK || type == EntityType.DROWNED) return Zombie.class;
        if (type == EntityType.SKELETON || type == EntityType.STRAY || type == EntityType.WITHER_SKELETON || type == EntityType.BOGGED) return Skeleton.class;
        if (type == EntityType.CREEPER) return Creeper.class;
        if (type == EntityType.VILLAGER) return org.bukkit.entity.Villager.class;
        if (type == EntityType.ARMOR_STAND) return org.bukkit.entity.ArmorStand.class;
        if (type == EntityType.SHULKER) return Shulker.class;
        if (type == EntityType.AREA_EFFECT_CLOUD) return AreaEffectCloud.class;
        if (PROJECTILE_TYPES.contains(type)) return Projectile.class;
        if (MONSTER_TYPES.contains(type)) return Monster.class;
        if (type == EntityType.COW || type == EntityType.PIG || type == EntityType.SHEEP || type == EntityType.CHICKEN
            || type == EntityType.WOLF || type == EntityType.CAT || type == EntityType.BEE || type == EntityType.FOX
            || type == EntityType.RABBIT || type == EntityType.HORSE) return Animals.class;
        if (type == EntityType.IRON_GOLEM || type == EntityType.SNOW_GOLEM) return Creature.class;
        if (NON_LIVING_TYPES.contains(type)) return Entity.class;
        return Mob.class;
    }

    private static Entity wrapCraftEntity(
        RineWorld world,
        int entityId,
        UUID uuid,
        String rawName,
        EntityType type,
        double x,
        double y,
        double z,
        Entity proxy
    ) {
        ServerLevel level = world != null ? world.nmsLevel() : null;
        net.minecraft.world.entity.Entity nms = level != null ? level.getEntity(entityId) : null;
        if (nms == null) {
            nms = instantiateNms(type, rawName, level);
            nms.setId(entityId);
            nms.valid = true;
            if (level != null) {
                level.registerPluginEntity(nms);
            }
        }
        nms.setPosRaw(x, y, z);
        if (proxy instanceof Zombie zom && nms instanceof net.minecraft.world.entity.monster.Zombie nz) {
            return new CraftZombie(zom, nz);
        }
        if (proxy instanceof Skeleton sk && nms instanceof AbstractSkeleton nsk) {
            return new CraftSkeleton(sk, nsk);
        }
        if (proxy instanceof Creeper cr && nms instanceof net.minecraft.world.entity.monster.Creeper ncr) {
            return new CraftCreeper(cr, ncr);
        }
        if (proxy instanceof org.bukkit.entity.Villager vil && nms instanceof net.minecraft.world.entity.npc.Villager nvil) {
            return new CraftVillager(vil, nvil);
        }
        if (proxy instanceof org.bukkit.entity.ArmorStand as && nms instanceof ArmorStand nas) {
            return new CraftArmorStand(as, nas);
        }
        if (proxy instanceof Shulker sh && nms instanceof net.minecraft.world.entity.monster.Shulker nsh) {
            return new CraftShulker(sh, nsh);
        }
        if (proxy instanceof AreaEffectCloud aec && nms instanceof net.minecraft.world.entity.AreaEffectCloud naec) {
            return new CraftAreaEffectCloud(aec, naec);
        }
        if (proxy instanceof Projectile proj) {
            return new CraftProjectile(proj, nms);
        }
        if (proxy instanceof Monster mon && nms instanceof net.minecraft.world.entity.monster.Monster nmon) {
            return new CraftMonster(mon, nmon);
        }
        if (proxy instanceof Animals ani && nms instanceof net.minecraft.world.entity.animal.Animal nani) {
            return new CraftAnimals(ani, nani);
        }
        if (proxy instanceof Ageable age && nms instanceof net.minecraft.world.entity.AgeableMob nage) {
            return new CraftAgeable(age, nage);
        }
        if (proxy instanceof Creature cre && nms instanceof net.minecraft.world.entity.PathfinderMob ncre) {
            return new CraftCreature(cre, ncre);
        }
        if (proxy instanceof Mob mob && nms instanceof net.minecraft.world.entity.Mob nmob) {
            return new CraftMob(mob, nmob);
        }
        if (proxy instanceof LivingEntity le && nms instanceof net.minecraft.world.entity.LivingEntity nle) {
            return new CraftLivingEntity(le, nle);
        }
        return new CraftEntity(proxy, nms);
    }

    private static net.minecraft.world.entity.Entity instantiateNms(EntityType type, String rawName, ServerLevel level) {
        return switch (type) {
            case ZOMBIE -> new net.minecraft.world.entity.monster.Zombie(level);
            case HUSK -> new Husk(level);
            case DROWNED -> new Drowned(level);
            case ZOMBIFIED_PIGLIN -> new ZombifiedPiglin(level);
            case SKELETON -> new net.minecraft.world.entity.monster.Skeleton(level);
            case WITHER_SKELETON -> new WitherSkeleton(level);
            case STRAY -> new Stray(level);
            case BOGGED -> new Bogged(level);
            case CREEPER -> new net.minecraft.world.entity.monster.Creeper(level);
            case SPIDER -> new Spider(level);
            case CAVE_SPIDER -> new CaveSpider(level);
            case ENDERMAN -> new EnderMan(level);
            case PILLAGER -> new Pillager(level);
            case VILLAGER -> new net.minecraft.world.entity.npc.Villager(level);
            case COW -> new net.minecraft.world.entity.animal.Cow(level);
            case PIG -> new net.minecraft.world.entity.animal.Pig(level);
            case SHEEP -> new net.minecraft.world.entity.animal.Sheep(level);
            case CHICKEN -> new net.minecraft.world.entity.animal.Chicken(level);
            case WOLF -> new net.minecraft.world.entity.animal.Wolf(level);
            case CAT -> new net.minecraft.world.entity.animal.Cat(level);
            case IRON_GOLEM -> new net.minecraft.world.entity.animal.IronGolem(level);
            case SNOW_GOLEM -> new net.minecraft.world.entity.animal.SnowGolem(level);
            case ARMOR_STAND -> new ArmorStand(level, 0.0, 64.0, 0.0);
            case SHULKER -> new net.minecraft.world.entity.monster.Shulker(EntityTypes.SHULKER, level);
            case AREA_EFFECT_CLOUD -> new net.minecraft.world.entity.AreaEffectCloud(level, 0.0, 64.0, 0.0);
            default -> {
                if (MONSTER_TYPES.contains(type)) {
                    yield new net.minecraft.world.entity.monster.Monster(
                        (net.minecraft.world.entity.EntityType<net.minecraft.world.entity.monster.Monster>) EntityTypes.byKey(rawName),
                        level
                    );
                }
                if (NON_LIVING_TYPES.contains(type)) {
                    yield new net.minecraft.world.entity.Entity(EntityTypes.byKey(rawName), level);
                }
                yield new net.minecraft.world.entity.Mob(
                    (net.minecraft.world.entity.EntityType<net.minecraft.world.entity.Mob>) EntityTypes.byKey(rawName),
                    level
                );
            }
        };
    }

    public static Entity createDelegate(int entityId, UUID uuid, String entityType, World bukkitWorld) {
        RineWorld rw = bukkitWorld != null
            ? RineServer.get().worldForDim(bukkitWorld.getName())
            : RineServer.get().worldForDim("minecraft:overworld");
        EntityType et = parseEntityType(entityType);
        return new RineEntity(rw, entityId, uuid, et, entityType, 0.0, 64.0, 0.0).rawProxy;
    }

    public static Entity create(RineWorld world, int entityId, String entityType, double x, double y, double z) {
        EntityType et = parseEntityType(entityType);
        return new RineEntity(world, entityId, null, et, entityType, x, y, z).asBukkit();
    }

    public static Entity create(int entityId, UUID uuid, String entityType, World bukkitWorld) {
        RineWorld rw = bukkitWorld != null
            ? RineServer.get().worldForDim(bukkitWorld.getName())
            : RineServer.get().worldForDim("minecraft:overworld");
        EntityType et = parseEntityType(entityType);
        return new RineEntity(rw, entityId, uuid, et, entityType, 0.0, 64.0, 0.0).asBukkit();
    }

    public static LivingEntity createLiving(RineWorld world, int entityId, String entityType, double x, double y, double z) {
        EntityType et = parseEntityType(entityType);
        RineEntity ent = new RineEntity(world, entityId, null, et, entityType, x, y, z);
        if (ent.bukkitEntity instanceof LivingEntity le) return le;
        return Proxies.implement(LivingEntity.class, ent);
    }

    public static EntityType parseEntityType(String raw) {
        String s = raw == null ? "" : raw.startsWith("minecraft:") ? raw.substring(10) : raw;
        try {
            return EntityType.valueOf(s.toUpperCase());
        } catch (IllegalArgumentException ignored) {
            return EntityType.UNKNOWN;
        }
    }

    public Entity asBukkit() { return bukkitEntity; }
    public org.bukkit.Server getServer() { return RineServer.get().asBukkit(); }
    public io.papermc.paper.threadedregions.scheduler.EntityScheduler getScheduler() { return entityScheduler; }
    public int getEntityId() { return entityId; }
    public UUID getUniqueId() { return uuid; }
    public EntityType getType() { return type; }
    public World getWorld() { return world.asBukkit(); }
    public Location getLocation() { return new Location(world.asBukkit(), x, y, z); }
    public String getName() { return rawName; }
    public double getHealth() { return health; }
    public void setHealth(double health) { this.health = Math.max(0.0, Math.min(maxHealth, health)); }
    public double getMaxHealth() { return maxHealth; }
    public Vector getVelocity() { return velocity.clone(); }
    public void setVelocity(Vector v) {
        if (v == null) return;
        this.velocity = v.clone();
        NativeBridge.pushAction(RineJson.action("set_entity_velocity",
            "entity_id", entityId, "vx", v.getX(), "vy", v.getY(), "vz", v.getZ()));
    }
    public boolean isDead() { return dead; }
    public boolean isValid() { return !dead; }
    public void remove() {
        this.dead = true;
        NativeBridge.pushAction(RineJson.action("remove_entity", "entity_id", entityId));
    }
    public boolean teleport(Location loc) {
        if (loc == null) return false;
        this.x = loc.getX(); this.y = loc.getY(); this.z = loc.getZ();
        return true;
    }
    public ProjectileSource getShooter() { return shooter; }
    public void setShooter(ProjectileSource source) { this.shooter = source; }
    public PersistentDataContainer getPersistentDataContainer() { return pdc.asBukkit(); }

    public boolean hasGravity() { return gravity; }
    public void setGravity(boolean gravity) {
        this.gravity = gravity;
        NativeBridge.pushAction(RineJson.action("set_entity_flags", "entity_id", entityId, "no_gravity", !gravity));
    }
    public boolean isInvisible() { return invisible; }
    public void setInvisible(boolean invisible) {
        this.invisible = invisible;
        NativeBridge.pushAction(RineJson.action("set_entity_flags", "entity_id", entityId, "invisible", invisible));
    }
    public boolean isInvulnerable() { return invulnerable; }
    public void setInvulnerable(boolean invulnerable) {
        this.invulnerable = invulnerable;
        NativeBridge.pushAction(RineJson.action("set_entity_flags", "entity_id", entityId, "invulnerable", invulnerable));
    }
    public boolean isSilent() { return silent; }
    public void setSilent(boolean silent) {
        this.silent = silent;
        NativeBridge.pushAction(RineJson.action("set_entity_flags", "entity_id", entityId, "silent", silent));
    }
    public boolean isPersistent() { return persistent; }
    public void setPersistent(boolean persistent) { this.persistent = persistent; }
    public String getCustomName() { return customName; }
    public void setCustomName(String name) {
        this.customName = name;
        NativeBridge.pushAction(RineJson.action("set_entity_flags", "entity_id", entityId,
            "custom_name", name == null ? "" : name));
    }
    public boolean isCustomNameVisible() { return customNameVisible; }
    public void setCustomNameVisible(boolean flag) {
        this.customNameVisible = flag;
        NativeBridge.pushAction(RineJson.action("set_entity_flags", "entity_id", entityId, "custom_name_visible", flag));
    }
    public Pose getPose() { return Pose.STANDING; }
    public double getWidth() { return 0.6; }
    public double getHeight() { return 1.8; }
    public BoundingBox getBoundingBox() {
        return new BoundingBox(x - 0.3, y, z - 0.3, x + 0.3, y + 1.8, z + 0.3);
    }

    public Set<String> getScoreboardTags() {
        return Collections.unmodifiableSet(scoreboardTags);
    }

    public boolean addScoreboardTag(String tag) {
        return tag != null && scoreboardTags.size() < 1024 && scoreboardTags.add(tag);
    }

    public boolean removeScoreboardTag(String tag) {
        return tag != null && scoreboardTags.remove(tag);
    }

    public void setMetadata(String metadataKey, MetadataValue newMetadataValue) {
        setMetadata(metadata, metadataKey, newMetadataValue);
    }

    public List<MetadataValue> getMetadata(String metadataKey) {
        return getMetadata(metadata, metadataKey);
    }

    public boolean hasMetadata(String metadataKey) {
        return hasMetadata(metadata, metadataKey);
    }

    public void removeMetadata(String metadataKey, Plugin owningPlugin) {
        removeMetadata(metadata, metadataKey, owningPlugin);
    }

    static void setMetadata(Map<String, List<MetadataValue>> store, String key, MetadataValue value) {
        if (key == null || value == null) return;
        synchronized (store) {
            List<MetadataValue> list = store.computeIfAbsent(key, k -> new CopyOnWriteArrayList<>());
            Plugin owner = value.getOwningPlugin();
            list.removeIf(existing -> Objects.equals(existing.getOwningPlugin(), owner));
            list.add(value);
        }
    }

    static List<MetadataValue> getMetadata(Map<String, List<MetadataValue>> store, String key) {
        if (key == null) return Collections.emptyList();
        synchronized (store) {
            List<MetadataValue> list = store.get(key);
            return (list == null || list.isEmpty()) ? Collections.emptyList() : Collections.unmodifiableList(new ArrayList<>(list));
        }
    }

    static boolean hasMetadata(Map<String, List<MetadataValue>> store, String key) {
        if (key == null) return false;
        synchronized (store) {
            List<MetadataValue> list = store.get(key);
            return list != null && !list.isEmpty();
        }
    }

    static void removeMetadata(Map<String, List<MetadataValue>> store, String key, Plugin owningPlugin) {
        if (key == null || owningPlugin == null) return;
        synchronized (store) {
            List<MetadataValue> list = store.get(key);
            if (list == null) return;
            list.removeIf(existing -> Objects.equals(existing.getOwningPlugin(), owningPlugin));
            if (list.isEmpty()) store.remove(key, list);
        }
    }
    public List<Entity> getPassengers() { return Collections.unmodifiableList(passengers); }
    public boolean addPassenger(Entity passenger) {
        if (passenger == null) return false;
        passengers.add(passenger);
        if (passenger instanceof org.bukkit.entity.Player pl) {
            RinePlayer rp = RineServer.get().getOnlinePlayerImpl(pl.getName());
            if (rp != null) rp.setVehicleInternal(bukkitEntity);
        }
        NativeBridge.pushAction(RineJson.action("add_passenger", "vehicle_id", entityId, "passenger_id", passenger.getEntityId()));
        return true;
    }
    public boolean removePassenger(Entity passenger) {
        if (passenger == null) return false;
        passengers.remove(passenger);
        if (passenger instanceof org.bukkit.entity.Player pl) {
            RinePlayer rp = RineServer.get().getOnlinePlayerImpl(pl.getName());
            if (rp != null && rp.getVehicle() == bukkitEntity) rp.setVehicleInternal(null);
        }
        NativeBridge.pushAction(RineJson.action("remove_passenger", "vehicle_id", entityId, "passenger_id", passenger.getEntityId()));
        return true;
    }
    public boolean eject() {
        if (passengers.isEmpty()) return false;
        for (Entity p : passengers) {
            if (p instanceof org.bukkit.entity.Player pl) {
                RinePlayer rp = RineServer.get().getOnlinePlayerImpl(pl.getName());
                if (rp != null && rp.getVehicle() == bukkitEntity) rp.setVehicleInternal(null);
            }
        }
        passengers.clear();
        NativeBridge.pushAction(RineJson.action("eject_passengers", "entity_id", entityId));
        return true;
    }
    public boolean isInsideVehicle() { return vehicle != null; }
    public Entity getVehicle() { return vehicle; }
    public boolean leaveVehicle() {
        if (vehicle == null) return false;
        int vid = vehicle.getEntityId();
        vehicle = null;
        NativeBridge.pushAction(RineJson.action("remove_passenger", "vehicle_id", vid, "passenger_id", entityId));
        return true;
    }
}
