package rine.paper;

import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Monster;
import org.bukkit.entity.Projectile;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.projectiles.ProjectileSource;
import org.bukkit.util.Vector;

import java.nio.charset.StandardCharsets;
import java.util.Set;
import java.util.UUID;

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
    private ProjectileSource shooter;
    private final RinePersistentDataContainer pdc = new RinePersistentDataContainer();
    private final Entity bukkitEntity;

    private RineEntity(RineWorld world, int entityId, EntityType type, String rawName, double x, double y, double z) {
        this.world = world;
        this.entityId = entityId;
        this.uuid = UUID.nameUUIDFromBytes(("rine:entity:" + entityId + ":" + rawName).getBytes(StandardCharsets.UTF_8));
        this.type = type != null ? type : EntityType.UNKNOWN;
        this.rawName = rawName != null ? rawName : this.type.name().toLowerCase();
        this.x = x;
        this.y = y;
        this.z = z;
        Class<? extends Entity> iface = classify(this.type);
        this.bukkitEntity = Proxies.implement(iface, this);
    }

    private static Class<? extends Entity> classify(EntityType type) {
        if (PROJECTILE_TYPES.contains(type)) return Projectile.class;
        if (MONSTER_TYPES.contains(type)) return Monster.class;
        if (NON_LIVING_TYPES.contains(type)) return Entity.class;
        return LivingEntity.class;
    }

    public static Entity create(RineWorld world, int entityId, String entityType, double x, double y, double z) {
        EntityType et = parseEntityType(entityType);
        return new RineEntity(world, entityId, et, entityType, x, y, z).asBukkit();
    }

    public static LivingEntity createLiving(RineWorld world, int entityId, String entityType, double x, double y, double z) {
        EntityType et = parseEntityType(entityType);
        RineEntity ent = new RineEntity(world, entityId, et, entityType, x, y, z);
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
}
