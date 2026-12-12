package org.bukkit.craftbukkit.inventory;

import io.papermc.paper.persistence.PersistentDataContainerView;
import net.kyori.adventure.text.Component;
import net.minecraft.world.item.Item;
import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.Damageable;
import org.bukkit.inventory.meta.ItemMeta;
import org.bukkit.persistence.PersistentDataContainer;
import rine.paper.RinePersistentDataContainer;
import rine.paper.RineServer;

import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.function.Consumer;

/**
 * CraftBukkit `CraftItemStack` extending `org.bukkit.inventory.ItemStack` and exposing
 * `public net.minecraft.world.item.ItemStack handle;` for direct NMS access.
 */
@SuppressWarnings("deprecation")
public class CraftItemStack extends ItemStack {
    public static final CraftItemStack EMPTY = new CraftItemStack(net.minecraft.world.item.ItemStack.EMPTY);

    public net.minecraft.world.item.ItemStack handle;

    private CraftItemStack(net.minecraft.world.item.ItemStack handle) {
        super();
        this.handle = handle != null ? handle : net.minecraft.world.item.ItemStack.EMPTY;
    }

    public static CraftItemStack emptyStack() {
        return new CraftItemStack(net.minecraft.world.item.ItemStack.EMPTY);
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
    public void setType(Material type) {
        if (this == EMPTY) return;
        if (type == null || type == Material.AIR) {
            this.handle = net.minecraft.world.item.ItemStack.EMPTY;
            return;
        }
        int amt = (handle == null || handle.isEmpty()) ? 1 : Math.max(1, handle.getCount());
        ItemMeta prevMeta = handle != null ? handle.getBukkitMeta() : null;
        net.minecraft.world.item.ItemStack next = new net.minecraft.world.item.ItemStack(
            Item.byId("minecraft:" + type.name().toLowerCase()), amt
        );
        if (prevMeta != null) {
            next.setBukkitMeta(prevMeta.clone());
        }
        this.handle = next;
    }

    @Override
    public ItemStack withType(Material type) {
        CraftItemStack copy = new CraftItemStack(handle == null ? net.minecraft.world.item.ItemStack.EMPTY : handle.copy());
        copy.setType(type);
        return copy;
    }

    @Override
    public int getAmount() {
        return handle == null || handle.isEmpty() ? 0 : handle.getCount();
    }

    @Override
    public void setAmount(int amount) {
        if (this == EMPTY) return;
        if (amount <= 0) {
            this.handle = net.minecraft.world.item.ItemStack.EMPTY;
            return;
        }
        if (handle == null || handle == net.minecraft.world.item.ItemStack.EMPTY) {
            return;
        }
        handle.setCount(amount);
    }

    @Override
    public int getMaxStackSize() {
        Material m = getType();
        if (m == Material.AIR) return 64;
        int max = m.getMaxStackSize();
        return max > 0 ? max : 64;
    }

    @Override
    public boolean isEmpty() {
        return handle == null || handle.isEmpty();
    }

    @Override
    public boolean hasItemMeta() {
        return handle != null && !handle.isEmpty() && handle.getBukkitMeta() != null;
    }

    @Override
    public ItemMeta getItemMeta() {
        if (isEmpty()) return null;
        ItemMeta meta = handle.getBukkitMeta();
        if (meta != null) return meta.clone();
        return Bukkit.getItemFactory().getItemMeta(getType());
    }

    @Override
    public boolean setItemMeta(ItemMeta itemMeta) {
        if (this == EMPTY) return false;
        if (isEmpty()) return false;
        if (itemMeta == null) {
            handle.setBukkitMeta(null);
            return true;
        }
        handle.setBukkitMeta(itemMeta.clone());
        return true;
    }

    @Override
    public PersistentDataContainerView getPersistentDataContainer() {
        ItemMeta meta = hasItemMeta() ? handle.getBukkitMeta() : null;
        if (meta != null) return meta.getPersistentDataContainer();
        return new RinePersistentDataContainer().asBukkit();
    }

    @Override
    public boolean editPersistentDataContainer(Consumer<PersistentDataContainer> consumer) {
        if (consumer == null || isEmpty()) return false;
        ItemMeta meta = getItemMeta();
        if (meta == null) return false;
        consumer.accept(meta.getPersistentDataContainer());
        return setItemMeta(meta);
    }

    @Override
    public String translationKey() {
        Material m = getType();
        String prefix = m.isBlock() ? "block.minecraft." : "item.minecraft.";
        return prefix + m.name().toLowerCase();
    }

    @Override
    public Component effectiveName() {
        if (hasItemMeta()) {
            ItemMeta meta = handle.getBukkitMeta();
            if (meta.hasDisplayName()) {
                Component dn = meta.displayName();
                if (dn != null) return dn;
            }
            if (meta.hasCustomName()) {
                Component cn = meta.customName();
                if (cn != null) return cn;
            }
            if (meta.hasItemName()) {
                Component in = meta.itemName();
                if (in != null) return in;
            }
        }
        return Component.translatable(translationKey());
    }

    @Override
    public Component displayName() {
        return effectiveName();
    }

    @Override
    public List<String> getLore() {
        if (!hasItemMeta()) return null;
        ItemMeta meta = handle.getBukkitMeta();
        return meta.hasLore() ? meta.getLore() : null;
    }

    @Override
    public List<Component> lore() {
        if (!hasItemMeta()) return null;
        ItemMeta meta = handle.getBukkitMeta();
        return meta.hasLore() ? meta.lore() : null;
    }

    @Override
    public void setLore(List<String> lore) {
        if (isEmpty()) return;
        ItemMeta meta = getItemMeta();
        if (meta != null) {
            meta.setLore(lore);
            setItemMeta(meta);
        }
    }

    @Override
    public void lore(List<? extends Component> lore) {
        if (isEmpty()) return;
        ItemMeta meta = getItemMeta();
        if (meta != null) {
            meta.lore(lore);
            setItemMeta(meta);
        }
    }

    @Override
    public Map<Enchantment, Integer> getEnchantments() {
        if (!hasItemMeta()) return Collections.emptyMap();
        return handle.getBukkitMeta().getEnchants();
    }

    @Override
    public boolean containsEnchantment(Enchantment ench) {
        return ench != null && hasItemMeta() && handle.getBukkitMeta().hasEnchant(ench);
    }

    @Override
    public int getEnchantmentLevel(Enchantment ench) {
        return (ench != null && hasItemMeta()) ? handle.getBukkitMeta().getEnchantLevel(ench) : 0;
    }

    @Override
    public void addEnchantment(Enchantment ench, int level) {
        if (ench == null) throw new IllegalArgumentException("Enchantment cannot be null");
        if (level < ench.getStartLevel() || level > ench.getMaxLevel()) {
            throw new IllegalArgumentException("Enchantment level is either too low or too high (given " + level + ")");
        }
        if (!ench.canEnchantItem(this)) {
            throw new IllegalArgumentException("Specified enchantment cannot be applied to this itemstack");
        }
        addUnsafeEnchantment(ench, level);
    }

    @Override
    public void addUnsafeEnchantment(Enchantment ench, int level) {
        if (ench == null || isEmpty()) return;
        ItemMeta meta = getItemMeta();
        if (meta != null) {
            meta.addEnchant(ench, level, true);
            setItemMeta(meta);
        }
    }

    @Override
    public int removeEnchantment(Enchantment ench) {
        if (ench == null || !hasItemMeta()) return 0;
        ItemMeta meta = getItemMeta();
        int prev = meta.getEnchantLevel(ench);
        if (meta.removeEnchant(ench)) {
            setItemMeta(meta);
        }
        return prev;
    }

    @Override
    public void removeEnchantments() {
        if (!hasItemMeta()) return;
        ItemMeta meta = getItemMeta();
        if (meta != null) {
            meta.removeEnchantments();
            setItemMeta(meta);
        }
    }

    @Override
    public short getDurability() {
        if (!hasItemMeta()) return 0;
        ItemMeta meta = handle.getBukkitMeta();
        if (meta instanceof Damageable d) return (short) d.getDamage();
        return 0;
    }

    @Override
    public void setDurability(short durability) {
        if (isEmpty()) return;
        ItemMeta meta = getItemMeta();
        if (meta instanceof Damageable d) {
            d.setDamage(Math.max(0, durability));
            setItemMeta(meta);
        }
    }

    @Override
    public ItemStack clone() {
        return new CraftItemStack(handle == null ? net.minecraft.world.item.ItemStack.EMPTY : handle.copy());
    }

    @Override
    public Map<String, Object> serialize() {
        Map<String, Object> result = new LinkedHashMap<>();
        result.put("v", 5023);
        result.put("type", getType().name());
        if (getAmount() != 1) {
            result.put("amount", getAmount());
        }
        if (hasItemMeta()) {
            result.put("meta", getItemMeta());
        }
        return result;
    }

    @Override
    public byte[] serializeAsBytes() {
        try {
            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            DataOutputStream dos = new DataOutputStream(baos);
            dos.writeByte('R');
            dos.writeByte('I');
            dos.writeByte(1);
            dos.writeUTF(getType().name());
            dos.writeInt(getAmount());
            String snbt = hasItemMeta() ? RineServer.SimpleItemMeta.toComponentsSnbt(handle.getBukkitMeta()) : null;
            dos.writeBoolean(snbt != null && !snbt.isEmpty());
            if (snbt != null && !snbt.isEmpty()) {
                dos.writeUTF(snbt);
            }
            dos.flush();
            return baos.toByteArray();
        } catch (Exception e) {
            return new byte[0];
        }
    }

    @Override
    public boolean isSimilar(ItemStack stack) {
        if (stack == null) return false;
        if (stack == this) return true;
        if (isEmpty() && stack.isEmpty()) return true;
        if (getType() != stack.getType()) return false;
        boolean m1 = hasItemMeta();
        boolean m2 = stack.hasItemMeta();
        if (!m1 && !m2) return true;
        return Bukkit.getItemFactory().equals(m1 ? getItemMeta() : null, m2 ? stack.getItemMeta() : null);
    }

    @Override
    public boolean equals(Object obj) {
        if (this == obj) return true;
        if (!(obj instanceof ItemStack other)) return false;
        if (isEmpty() && other.isEmpty()) return true;
        return getAmount() == other.getAmount() && isSimilar(other);
    }

    @Override
    public int hashCode() {
        if (isEmpty()) return 0;
        int h = Objects.hash(getType(), getAmount());
        if (hasItemMeta()) {
            h = 31 * h + Objects.hashCode(RineServer.SimpleItemMeta.toComponentsSnbt(handle.getBukkitMeta()));
        }
        return h;
    }

    @Override
    public String toString() {
        StringBuilder sb = new StringBuilder("ItemStack{")
            .append(getType().name())
            .append(" x ")
            .append(getAmount());
        if (hasItemMeta()) {
            sb.append(", ").append(handle.getBukkitMeta());
        }
        return sb.append('}').toString();
    }

    public static net.minecraft.world.item.ItemStack asNMSCopy(ItemStack original) {
        if (original instanceof CraftItemStack cis) {
            return cis.handle == null ? net.minecraft.world.item.ItemStack.EMPTY : cis.handle.copy();
        }
        if (original == null || original.getType() == Material.AIR || original.getAmount() <= 0) {
            return net.minecraft.world.item.ItemStack.EMPTY;
        }
        String id = "minecraft:" + original.getType().name().toLowerCase();
        net.minecraft.world.item.ItemStack nms = new net.minecraft.world.item.ItemStack(Item.byId(id), original.getAmount());
        try {
            if (original.hasItemMeta()) {
                ItemMeta meta = original.getItemMeta();
                if (meta != null) nms.setBukkitMeta(meta.clone());
            }
        } catch (Throwable ignored) {}
        return nms;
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
