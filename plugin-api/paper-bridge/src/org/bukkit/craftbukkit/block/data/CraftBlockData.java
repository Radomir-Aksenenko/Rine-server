package org.bukkit.craftbukkit.block.data;

import net.minecraft.world.level.block.state.BlockState;
import org.bukkit.Color;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.SoundGroup;
import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.block.BlockSupport;
import org.bukkit.block.PistonMoveReaction;
import org.bukkit.block.data.BlockData;
import org.bukkit.block.structure.Mirror;
import org.bukkit.block.structure.StructureRotation;
import org.bukkit.inventory.ItemStack;
import org.bukkit.util.VoxelShape;
import rine.paper.RineBlockData;

/**
 * CraftBukkit {@code CraftBlockData} delegating to {@link RineBlockData} while preserving the
 * backing NMS {@link BlockState}.
 */
public class CraftBlockData implements BlockData {
    private final BlockData delegate;
    private final BlockState state;

    public CraftBlockData(BlockState state) {
        this.state = state != null ? state : BlockState.AIR;
        this.delegate = RineBlockData.ofSpec(this.state.getSpec());
    }

    public CraftBlockData(BlockData delegate, BlockState state) {
        this.delegate = delegate != null
            ? delegate
            : RineBlockData.ofSpec(state != null ? state.getSpec() : "minecraft:air");
        this.state = state != null ? state : BlockState.ofSpec(this.delegate.getAsString());
    }

    public BlockState getState() {
        return state;
    }

    public static CraftBlockData fromData(BlockState state) {
        return new CraftBlockData(state);
    }

    public static CraftBlockData createData(String data) {
        return new CraftBlockData(BlockState.ofSpec(data));
    }

    @Override public Material getMaterial() { return delegate.getMaterial(); }
    @Override public String getAsString() { return delegate.getAsString(); }
    @Override public String getAsString(boolean hideUnspecified) { return delegate.getAsString(hideUnspecified); }
    @Override public BlockData merge(BlockData data) { return delegate.merge(data); }
    @Override public boolean matches(BlockData data) { return delegate.matches(data); }
    @Override public BlockData clone() { return new CraftBlockData(delegate.clone(), state); }
    @Override public SoundGroup getSoundGroup() { return delegate.getSoundGroup(); }
    @Override public int getLightEmission() { return delegate.getLightEmission(); }
    @Override public boolean isOccluding() { return delegate.isOccluding(); }
    @Override public boolean requiresCorrectToolForDrops() { return delegate.requiresCorrectToolForDrops(); }
    @Override public boolean isPreferredTool(ItemStack tool) { return delegate.isPreferredTool(tool); }
    @Override public PistonMoveReaction getPistonMoveReaction() { return delegate.getPistonMoveReaction(); }
    @Override public boolean isSupported(Block block) { return delegate.isSupported(block); }
    @Override public boolean isSupported(Location location) { return delegate.isSupported(location); }
    @Override public boolean isFaceSturdy(BlockFace face, BlockSupport support) { return delegate.isFaceSturdy(face, support); }
    @Override public VoxelShape getCollisionShape(Location location) { return delegate.getCollisionShape(location); }
    @Override public Color getMapColor() { return delegate.getMapColor(); }
    @Override public Material getPlacementMaterial() { return delegate.getPlacementMaterial(); }
    @Override public void rotate(StructureRotation rotation) { delegate.rotate(rotation); }
    @Override public void mirror(Mirror mirror) { delegate.mirror(mirror); }
    @Override public void copyTo(BlockData other) { delegate.copyTo(other); }
    @Override public org.bukkit.block.BlockState createBlockState() { return delegate.createBlockState(); }
    @Override public float getDestroySpeed(ItemStack itemStack, boolean considerEnchants) { return delegate.getDestroySpeed(itemStack, considerEnchants); }
    @Override public boolean isRandomlyTicked() { return delegate.isRandomlyTicked(); }
    @Override public boolean isReplaceable() { return delegate.isReplaceable(); }

    @Override
    public boolean equals(Object obj) {
        if (this == obj) return true;
        if (!(obj instanceof BlockData other)) return false;
        return getAsString().equals(other.getAsString());
    }

    @Override
    public int hashCode() {
        return getAsString().hashCode();
    }

    @Override
    public String toString() {
        return "CraftBlockData{" + getAsString() + "}";
    }
}
