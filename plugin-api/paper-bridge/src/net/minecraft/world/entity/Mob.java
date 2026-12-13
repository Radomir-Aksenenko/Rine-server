package net.minecraft.world.entity;

import net.minecraft.network.syncher.EntityDataAccessor;
import net.minecraft.network.syncher.EntityDataSerializers;
import net.minecraft.network.syncher.SynchedEntityData;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.entity.ai.control.BodyRotationControl;
import net.minecraft.world.entity.ai.control.JumpControl;
import net.minecraft.world.entity.ai.control.LookControl;
import net.minecraft.world.entity.ai.control.MoveControl;
import net.minecraft.world.entity.ai.goal.FloatGoal;
import net.minecraft.world.entity.ai.goal.GoalSelector;
import net.minecraft.world.entity.ai.goal.LookAtPlayerGoal;
import net.minecraft.world.entity.ai.goal.RandomLookAroundGoal;
import net.minecraft.world.entity.ai.navigation.GroundPathNavigation;
import net.minecraft.world.entity.ai.navigation.PathNavigation;
import net.minecraft.world.entity.ai.sensing.Sensing;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.level.Level;
import rine.paper.NativeBridge;

/** Vanilla 26.3 `net.minecraft.world.entity.Mob`. */
public class Mob extends LivingEntity {
    private static final EntityDataAccessor<Byte> DATA_MOB_FLAGS_ID =
        SynchedEntityData.defineId(Mob.class, EntityDataSerializers.BYTE);

    protected LookControl lookControl;
    protected MoveControl moveControl;
    protected JumpControl jumpControl;
    private final BodyRotationControl bodyRotationControl;
    protected PathNavigation navigation;
    public final GoalSelector goalSelector;
    public GoalSelector targetSelector;
    private LivingEntity target;
    private final Sensing sensing;
    public boolean persistenceRequired = false;
    public boolean aware = true;

    public Mob(EntityType<? extends Mob> type, Level level) {
        super(type, level);
        this.goalSelector = new GoalSelector(this::getId, false);
        this.targetSelector = new GoalSelector(this::getId, true);
        this.lookControl = new LookControl(this);
        this.moveControl = new MoveControl(this);
        this.jumpControl = new JumpControl(this);
        this.bodyRotationControl = createBodyControl();
        this.navigation = createNavigation(level);
        this.sensing = new Sensing(this);
        if (level instanceof ServerLevel) {
            this.goalSelector.setSuppressSync(true);
            this.targetSelector.setSuppressSync(true);
            try {
                registerGoals();
            } finally {
                this.goalSelector.setSuppressSync(false);
                this.targetSelector.setSuppressSync(false);
            }
        }
    }

    protected void registerGoals() {
        this.goalSelector.addGoal(0, new FloatGoal(this));
        this.goalSelector.addGoal(8, new LookAtPlayerGoal(this, Player.class, 8.0f));
        this.goalSelector.addGoal(9, new RandomLookAroundGoal(this));
    }

    protected PathNavigation createNavigation(Level level) {
        return new GroundPathNavigation(this, level);
    }

    protected BodyRotationControl createBodyControl() {
        return new BodyRotationControl(this);
    }

    @Override
    protected void defineSynchedData() {
        super.defineSynchedData();
        entityData.define(DATA_MOB_FLAGS_ID, (byte) 0);
    }

    public LookControl getLookControl() { return lookControl; }
    public MoveControl getMoveControl() { return moveControl; }
    public JumpControl getJumpControl() { return jumpControl; }
    public PathNavigation getNavigation() { return navigation; }
    public Sensing getSensing() { return sensing; }
    public LivingEntity getTarget() { return target; }

    public void setTarget(LivingEntity target) {
        this.target = target;
        if (getId() != 0) {
            int tid = target != null ? target.getId() : 0;
            NativeBridge.pushAction("{\"action\":\"set_mob_ai_state\",\"entity_id\":" + getId() + ",\"target_eid\":" + tid + "}");
        }
    }

    public boolean isNoAi() {
        return (entityData.get(DATA_MOB_FLAGS_ID) & 1) != 0;
    }

    public void setNoAi(boolean noAi) {
        byte flags = entityData.get(DATA_MOB_FLAGS_ID);
        entityData.set(DATA_MOB_FLAGS_ID, noAi ? (byte) (flags | 1) : (byte) (flags & ~1));
        if (getId() != 0) {
            NativeBridge.pushAction("{\"action\":\"set_mob_ai_state\",\"entity_id\":" + getId() + ",\"no_ai\":" + noAi + "}");
        }
    }

    public void setPersistenceRequired() {
        setPersistenceRequired(true);
    }

    public void setPersistenceRequired(boolean persistenceRequired) {
        this.persistenceRequired = persistenceRequired;
        if (getId() != 0) {
            NativeBridge.pushAction("{\"action\":\"set_mob_ai_state\",\"entity_id\":" + getId() + ",\"persistent\":" + persistenceRequired + "}");
        }
    }

    public boolean isPersistenceRequired() { return persistenceRequired; }

    public void setAware(boolean aware) {
        this.aware = aware;
        if (getId() != 0) {
            NativeBridge.pushAction("{\"action\":\"set_mob_ai_state\",\"entity_id\":" + getId() + ",\"aware\":" + aware + "}");
        }
    }

    public boolean isAware() { return aware; }

    @Override
    public void tick() {
        super.tick();
        if (!isNoAi() && aware) {
            if (targetSelector.hasCustomJavaGoals()) {
                targetSelector.tick();
            }
            if (goalSelector.hasCustomJavaGoals()) {
                goalSelector.tick();
            }
        }
    }
}
