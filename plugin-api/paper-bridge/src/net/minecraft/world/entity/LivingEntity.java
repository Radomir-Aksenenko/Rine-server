package net.minecraft.world.entity;

import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.particles.ParticleOptions;
import net.minecraft.network.syncher.EntityDataAccessor;
import net.minecraft.network.syncher.EntityDataSerializers;
import net.minecraft.network.syncher.SynchedEntityData;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.damagesource.DamageSource;
import net.minecraft.world.effect.MobEffect;
import net.minecraft.world.effect.MobEffectInstance;
import net.minecraft.world.entity.ai.attributes.Attribute;
import net.minecraft.world.entity.ai.attributes.AttributeInstance;
import net.minecraft.world.entity.ai.attributes.AttributeMap;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.level.Level;
import org.bukkit.craftbukkit.entity.CraftLivingEntity;
import rine.paper.Proxies;

import java.util.EnumMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;

/** Vanilla 26.3 `net.minecraft.world.entity.LivingEntity`. */
public class LivingEntity extends Entity {
    protected static final EntityDataAccessor<Byte> DATA_LIVING_ENTITY_FLAGS =
        SynchedEntityData.defineId(LivingEntity.class, EntityDataSerializers.BYTE);
    public static final EntityDataAccessor<Float> DATA_HEALTH_ID =
        SynchedEntityData.defineId(LivingEntity.class, EntityDataSerializers.FLOAT);
    private static final EntityDataAccessor<List<ParticleOptions>> DATA_EFFECT_PARTICLES =
        SynchedEntityData.defineId(LivingEntity.class, EntityDataSerializers.PARTICLES);
    private static final EntityDataAccessor<Boolean> DATA_EFFECT_AMBIENCE_ID =
        SynchedEntityData.defineId(LivingEntity.class, EntityDataSerializers.BOOLEAN);
    public static final EntityDataAccessor<Integer> DATA_ARROW_COUNT_ID =
        SynchedEntityData.defineId(LivingEntity.class, EntityDataSerializers.INT);
    private static final EntityDataAccessor<Integer> DATA_STINGER_COUNT_ID =
        SynchedEntityData.defineId(LivingEntity.class, EntityDataSerializers.INT);
    private static final EntityDataAccessor<Optional<BlockPos>> SLEEPING_POS_ID =
        SynchedEntityData.defineId(LivingEntity.class, EntityDataSerializers.OPTIONAL_BLOCK_POS);

    private float health = 20.0f;
    private float maxHealth = 20.0f;
    public float yBodyRot;
    private float hurtDir = 0.0f;
    private final AttributeMap attributes = new AttributeMap();
    private final Map<Holder<MobEffect>, MobEffectInstance> activeEffects = new ConcurrentHashMap<>();
    private final Map<EquipmentSlot, ItemStack> equipment = new EnumMap<>(EquipmentSlot.class);

    public LivingEntity(EntityType<? extends LivingEntity> type, Level level) {
        super(type, level);
    }

    public LivingEntity(ServerLevel level) {
        super(level);
    }

    public LivingEntity(int id, UUID uuid, ServerLevel level) {
        super(id, uuid, level);
    }

    public LivingEntity(EntityType<? extends LivingEntity> type, int id, UUID uuid, Level level) {
        super(type, id, uuid, level);
    }

    @Override
    protected void defineSynchedData() {
        super.defineSynchedData();
        entityData.define(DATA_LIVING_ENTITY_FLAGS, (byte) 0);
        entityData.define(DATA_HEALTH_ID, 20.0f);
        entityData.define(DATA_EFFECT_PARTICLES, List.of());
        entityData.define(DATA_EFFECT_AMBIENCE_ID, false);
        entityData.define(DATA_ARROW_COUNT_ID, 0);
        entityData.define(DATA_STINGER_COUNT_ID, 0);
        entityData.define(SLEEPING_POS_ID, Optional.empty());
    }

    public float getHealth() { return health; }
    public void setHealth(float health) {
        this.health = health;
        entityData.set(DATA_HEALTH_ID, health);
    }
    public float getMaxHealth() { return maxHealth; }
    @Override public boolean isAlive() { return !isRemoved() && health > 0.0f; }

    public void setYBodyRot(float yBodyRot) { this.yBodyRot = yBodyRot; }
    public float getYBodyRot() { return yBodyRot; }
    public float getHurtDir() { return hurtDir; }
    public void setHurtDir(float hurtDir) { this.hurtDir = hurtDir; }

    public AttributeMap getAttributes() { return attributes; }
    public AttributeInstance getAttribute(Holder<Attribute> attribute) { return attributes.getInstance(attribute); }
    public float getScale() {
        double v = attributes.getValue(Attributes.SCALE);
        return v > 0.0 ? (float) v : 1.0f;
    }

    public Map<Holder<MobEffect>, MobEffectInstance> getActiveEffectsMap() {
        return activeEffects;
    }

    public ItemStack getItemBySlot(EquipmentSlot slot) {
        return equipment.getOrDefault(slot, ItemStack.EMPTY);
    }

    public void setItemSlot(EquipmentSlot slot, ItemStack stack) {
        if (slot != null) {
            equipment.put(slot, stack != null ? stack : ItemStack.EMPTY);
        }
    }

    public boolean hurtServer(ServerLevel level, DamageSource source, float amount) {
        return false;
    }

    @Override
    public CraftLivingEntity getBukkitEntity() {
        return (CraftLivingEntity) getOrCreateBukkitEntity(() -> {
            org.bukkit.entity.LivingEntity proxy = Proxies.implement(
                org.bukkit.entity.LivingEntity.class,
                new LivingBukkitDelegate(createRineDelegate())
            );
            return new CraftLivingEntity(proxy, this);
        });
    }

    public class LivingBukkitDelegate extends EntityBukkitDelegate {
        public LivingBukkitDelegate(org.bukkit.entity.Entity base) {
            super(base);
        }

        public double getHealth() { return LivingEntity.this.getHealth(); }
        public void setHealth(double health) { LivingEntity.this.setHealth((float) health); }
        public double getMaxHealth() { return LivingEntity.this.getMaxHealth(); }
        public double getEyeHeight() { return LivingEntity.this.getType().getHeight() * 0.85; }
        public double getEyeHeight(boolean ignorePose) { return getEyeHeight(); }
        public org.bukkit.Location getEyeLocation() {
            return new org.bukkit.Location(getWorld(), getX(), getY() + getEyeHeight(), getZ(), getYRot(), getXRot());
        }
    }
}
