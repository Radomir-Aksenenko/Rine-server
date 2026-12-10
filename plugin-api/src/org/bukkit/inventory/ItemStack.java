package org.bukkit.inventory;

import org.bukkit.Material;
import org.bukkit.enchantments.Enchantment;
import java.util.Collections;
import java.util.HashMap;
import java.util.Map;

public class ItemStack {
    private Material type;
    private int amount;
    private ItemMeta meta = new ItemMeta();
    private final Map<Enchantment, Integer> enchantments = new HashMap<>();

    public ItemStack(Material type) { this(type, 1); }
    public ItemStack(Material type, int amount) { this.type = type; this.amount = amount; }

    public Material getType() { return type; }
    public void setType(Material type) { this.type = type; }
    public int getAmount() { return amount; }
    public void setAmount(int amount) { this.amount = amount; }
    public ItemMeta getItemMeta() { return meta; }
    public void setItemMeta(ItemMeta meta) { if (meta != null) this.meta = meta; }
    public void addUnsafeEnchantment(Enchantment ench, int level) { enchantments.put(ench, level); }
    public Map<Enchantment, Integer> getEnchantments() { return Collections.unmodifiableMap(enchantments); }
}
