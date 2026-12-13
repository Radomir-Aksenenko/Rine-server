package net.minecraft.world.entity.monster;

import net.minecraft.core.Direction;
import net.minecraft.network.syncher.EntityDataAccessor;
import net.minecraft.network.syncher.EntityDataSerializers;
import net.minecraft.network.syncher.SynchedEntityData;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.level.Level;
import org.bukkit.block.BlockFace;
import org.bukkit.craftbukkit.entity.CraftShulker;
import rine.paper.Proxies;

/** Vanilla 26.3 `net.minecraft.world.entity.monster.Shulker`. */
public class Shulker extends Mob {
    protected static final EntityDataAccessor<Direction> DATA_ATTACH_FACE_ID =
        SynchedEntityData.defineId(Shulker.class, EntityDataSerializers.DIRECTION);
    protected static final EntityDataAccessor<Byte> DATA_PEEK_ID =
        SynchedEntityData.defineId(Shulker.class, EntityDataSerializers.BYTE);
    public static final EntityDataAccessor<Byte> DATA_COLOR_ID =
        SynchedEntityData.defineId(Shulker.class, EntityDataSerializers.BYTE);

    public Shulker(EntityType<? extends Shulker> type, Level level) {
        super(type, level);
    }

    @Override
    protected void defineSynchedData() {
        super.defineSynchedData();
        entityData.define(DATA_ATTACH_FACE_ID, Direction.DOWN);
        entityData.define(DATA_PEEK_ID, (byte) 0);
        entityData.define(DATA_COLOR_ID, (byte) 16);
    }

    public Direction getAttachFace() {
        return entityData.get(DATA_ATTACH_FACE_ID);
    }

    public void setAttachFace(Direction attachFace) {
        entityData.set(DATA_ATTACH_FACE_ID, attachFace != null ? attachFace : Direction.DOWN);
    }

    public int getRawPeekAmount() {
        return entityData.get(DATA_PEEK_ID);
    }

    public void setRawPeekAmount(int peekAmount) {
        entityData.set(DATA_PEEK_ID, (byte) peekAmount);
    }

    @Override
    public CraftShulker getBukkitEntity() {
        return (CraftShulker) getOrCreateBukkitEntity(() -> {
            org.bukkit.entity.Shulker proxy = Proxies.implement(
                org.bukkit.entity.Shulker.class,
                new ShulkerBukkitDelegate(createRineDelegate())
            );
            return new CraftShulker(proxy, this);
        });
    }

    public class ShulkerBukkitDelegate extends LivingBukkitDelegate {
        public ShulkerBukkitDelegate(org.bukkit.entity.Entity base) {
            super(base);
        }

        public float getPeek() {
            return Shulker.this.getRawPeekAmount() / 100.0f;
        }

        public void setPeek(float value) {
            Shulker.this.setRawPeekAmount(Math.max(0, Math.min(100, Math.round(value * 100.0f))));
        }

        public BlockFace getAttachedFace() {
            return switch (Shulker.this.getAttachFace()) {
                case UP -> BlockFace.UP;
                case NORTH -> BlockFace.NORTH;
                case SOUTH -> BlockFace.SOUTH;
                case WEST -> BlockFace.WEST;
                case EAST -> BlockFace.EAST;
                default -> BlockFace.DOWN;
            };
        }

        public void setAttachedFace(BlockFace face) {
            if (face == null) return;
            Direction dir = switch (face) {
                case UP -> Direction.UP;
                case NORTH -> Direction.NORTH;
                case SOUTH -> Direction.SOUTH;
                case WEST -> Direction.WEST;
                case EAST -> Direction.EAST;
                default -> Direction.DOWN;
            };
            Shulker.this.setAttachFace(dir);
        }
    }
}
