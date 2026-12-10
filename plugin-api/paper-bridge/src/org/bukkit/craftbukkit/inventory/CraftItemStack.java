package org.bukkit.craftbukkit.inventory;

import net.minecraft.world.item.Item;
import org.bukkit.Material;
import org.bukkit.inventory.ItemStack;

/**
 * CraftBukkit `CraftItemStack` extending `org.bukkit.inventory.ItemStack` and exposing
 * `public net.minecraft.world.item.ItemStack handle;` for direct NMS access.
 */
public class CraftItemStack extends ItemStack {
    public net.minecraft.world.item.ItemStack handle;

    private CraftItemStack(net.minecraft.world.item.ItemStack handle) {
        this.handle = handle != null ? handle : net.minecraft.world.item.ItemStack.EMPTY;
    }

    @Override
    public Material getType() {
        if (handle == null || handle.isEmpty()) return Material.AIR;
        String name = handle.getItem().getRegistryName();
        if (name.startsWith("minecraft:")) name = name.substring("minecraft:".length());
        Material mat = Material.matchMaterial(name);
        return mat != null ? mat : Material.AIR;
    }

    @Override
    public int getAmount() {
        return handle == null ? 0 : handle.getCount();
    }

    @Override
    public void setAmount(int amount) {
        if (handle != null && handle != net.minecraft.world.item.ItemStack.EMPTY) {
            handle.setCount(amount);
        }
    }

    @Override
    public boolean isEmpty() {
        return handle == null || handle.isEmpty();
    }

    @Override
    public ItemStack clone() {
        return new CraftItemStack(handle == null ? net.minecraft.world.item.ItemStack.EMPTY : handle.copy());
    }

    public static net.minecraft.world.item.ItemStack asNMSCopy(ItemStack original) {
        if (original instanceof CraftItemStack cis) {
            return cis.handle == null ? net.minecraft.world.item.ItemStack.EMPTY : cis.handle.copy();
        }
        if (original == null || original.getType() == Material.AIR || original.getAmount() <= 0) {
            return net.minecraft.world.item.ItemStack.EMPTY;
        }
        String id = "minecraft:" + original.getType().name().toLowerCase();
        return new net.minecraft.world.item.ItemStack(Item.byId(id), original.getAmount());
    }

    public static ItemStack asBukkitCopy(net.minecraft.world.item.ItemStack original) {
        return new CraftItemStack(original == null ? net.minecraft.world.item.ItemStack.EMPTY : original.copy());
    }

    public static CraftItemStack asCraftMirror(net.minecraft.world.item.ItemStack original) {
        return new CraftItemStack(original);
    }

    public static CraftItemStack asCraftCopy(ItemStack original) {
        return new CraftItemStack(asNMSCopy(original));
    }
}
