package net.minecraft.world.entity;

import net.minecraft.core.particles.ColorParticleOption;
import net.minecraft.core.particles.ParticleOptions;
import net.minecraft.core.particles.ParticleTypes;
import net.minecraft.network.syncher.EntityDataAccessor;
import net.minecraft.network.syncher.EntityDataSerializers;
import net.minecraft.network.syncher.SynchedEntityData;
import net.minecraft.world.level.Level;
import org.bukkit.craftbukkit.entity.CraftAreaEffectCloud;
import rine.paper.Proxies;

/** Vanilla 26.3 `net.minecraft.world.entity.AreaEffectCloud`. */
public class AreaEffectCloud extends Entity {
    private static final EntityDataAccessor<Float> DATA_RADIUS =
        SynchedEntityData.defineId(AreaEffectCloud.class, EntityDataSerializers.FLOAT);
    private static final EntityDataAccessor<Boolean> DATA_WAITING =
        SynchedEntityData.defineId(AreaEffectCloud.class, EntityDataSerializers.BOOLEAN);
    private static final EntityDataAccessor<ParticleOptions> DATA_PARTICLE =
        SynchedEntityData.defineId(AreaEffectCloud.class, EntityDataSerializers.PARTICLE);

    private int duration = 600;

    public AreaEffectCloud(EntityType<? extends AreaEffectCloud> type, Level level) {
        super(type, level);
    }

    public AreaEffectCloud(Level level, double x, double y, double z) {
        this(EntityTypes.AREA_EFFECT_CLOUD, level);
        setPos(x, y, z);
    }

    @Override
    protected void defineSynchedData() {
        super.defineSynchedData();
        entityData.define(DATA_RADIUS, 3.0f);
        entityData.define(DATA_WAITING, false);
        entityData.define(DATA_PARTICLE, ColorParticleOption.create(ParticleTypes.ENTITY_EFFECT, -1));
    }

    public float getRadius() { return entityData.get(DATA_RADIUS); }
    public void setRadius(float radius) { entityData.set(DATA_RADIUS, radius); }
    public int getDuration() { return duration; }
    public void setDuration(int duration) { this.duration = duration; }
    public ParticleOptions getParticle() { return entityData.get(DATA_PARTICLE); }
    public void setParticle(ParticleOptions particle) {
        entityData.set(DATA_PARTICLE, particle != null ? particle : ColorParticleOption.create(ParticleTypes.ENTITY_EFFECT, -1));
    }

    @Override
    public CraftAreaEffectCloud getBukkitEntity() {
        return (CraftAreaEffectCloud) getOrCreateBukkitEntity(() -> {
            org.bukkit.entity.AreaEffectCloud proxy = Proxies.implement(
                org.bukkit.entity.AreaEffectCloud.class,
                new AreaEffectCloudBukkitDelegate(createRineDelegate())
            );
            return new CraftAreaEffectCloud(proxy, this);
        });
    }

    public class AreaEffectCloudBukkitDelegate extends EntityBukkitDelegate {
        public AreaEffectCloudBukkitDelegate(org.bukkit.entity.Entity base) {
            super(base);
        }

        public float getRadius() { return AreaEffectCloud.this.getRadius(); }
        public void setRadius(float radius) { AreaEffectCloud.this.setRadius(radius); }
        public int getDuration() { return AreaEffectCloud.this.getDuration(); }
        public void setDuration(int duration) { AreaEffectCloud.this.setDuration(duration); }
    }
}
