package net.minecraft.world.entity.player;

import com.mojang.authlib.GameProfile;
import net.minecraft.network.syncher.EntityDataAccessor;
import net.minecraft.network.syncher.EntityDataSerializers;
import net.minecraft.network.syncher.SynchedEntityData;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.HumanoidArm;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.inventory.AbstractContainerMenu;
import org.bukkit.craftbukkit.entity.CraftHumanEntity;
import rine.paper.Proxies;

import java.util.OptionalInt;

/** Vanilla 26.3 `net.minecraft.world.entity.player.Player`. */
public class Player extends LivingEntity {
    protected static final EntityDataAccessor<HumanoidArm> DATA_PLAYER_MAIN_HAND =
        SynchedEntityData.defineId(Player.class, EntityDataSerializers.HUMANOID_ARM);
    public static final EntityDataAccessor<Byte> DATA_PLAYER_MODE_CUSTOMISATION =
        SynchedEntityData.defineId(Player.class, EntityDataSerializers.BYTE);
    private static final EntityDataAccessor<Float> DATA_PLAYER_ABSORPTION_ID =
        SynchedEntityData.defineId(Player.class, EntityDataSerializers.FLOAT);
    private static final EntityDataAccessor<Integer> DATA_SCORE_ID =
        SynchedEntityData.defineId(Player.class, EntityDataSerializers.INT);
    private static final EntityDataAccessor<OptionalInt> DATA_SHOULDER_PARROT_LEFT =
        SynchedEntityData.defineId(Player.class, EntityDataSerializers.OPTIONAL_UNSIGNED_INT);
    private static final EntityDataAccessor<OptionalInt> DATA_SHOULDER_PARROT_RIGHT =
        SynchedEntityData.defineId(Player.class, EntityDataSerializers.OPTIONAL_UNSIGNED_INT);

    private final GameProfile gameProfile;
    private final Inventory inventory;
    public AbstractContainerMenu containerMenu = new AbstractContainerMenu();

    public Player(ServerLevel level, GameProfile profile) {
        super(EntityTypes.PLAYER, nextEntityId(), profile.id(), level);
        this.gameProfile = profile;
        this.inventory = new Inventory(this);
    }

    @Override
    protected void defineSynchedData() {
        super.defineSynchedData();
        entityData.define(DATA_PLAYER_MAIN_HAND, HumanoidArm.RIGHT);
        entityData.define(DATA_PLAYER_MODE_CUSTOMISATION, (byte) 127);
        entityData.define(DATA_PLAYER_ABSORPTION_ID, 0.0f);
        entityData.define(DATA_SCORE_ID, 0);
        entityData.define(DATA_SHOULDER_PARROT_LEFT, OptionalInt.empty());
        entityData.define(DATA_SHOULDER_PARROT_RIGHT, OptionalInt.empty());
    }

    public GameProfile getGameProfile() { return gameProfile; }
    public String getScoreboardName() { return gameProfile.name(); }
    public Inventory getInventory() { return inventory; }

    @Override
    public CraftHumanEntity getBukkitEntity() {
        return (CraftHumanEntity) getOrCreateBukkitEntity(() -> {
            org.bukkit.entity.Player proxy = Proxies.implement(
                org.bukkit.entity.Player.class,
                new PlayerBukkitDelegate(createRineDelegate())
            );
            return new CraftHumanEntity(proxy, this);
        });
    }

    public class PlayerBukkitDelegate extends LivingBukkitDelegate {
        public PlayerBukkitDelegate(org.bukkit.entity.Entity base) {
            super(base);
        }

        @Override
        public String getName() {
            return (gameProfile != null && gameProfile.name() != null) ? gameProfile.name() : super.getName();
        }

        @Override
        public org.bukkit.entity.EntityType getType() {
            return org.bukkit.entity.EntityType.PLAYER;
        }
    }
}
