package rine.paper;

import net.kyori.adventure.text.Component;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.entity.HumanEntity;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.ItemStack;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.Iterator;
import java.util.List;
import java.util.ListIterator;
import java.util.concurrent.CopyOnWriteArrayList;

interface RineInventoryProxy {
    RineInventory rineInventoryDelegate();
}

/**
 * Full Bukkit/Paper virtual `Inventory` implementation supporting chest/typed inventories,
 * item stacking (`addItem`, `removeItem`, `firstEmpty`, `contains`, `iterator`), viewer tracking,
 * and live `set_virtual_inventory_slot` updates to all open viewers.
 */
public final class RineInventory implements RineInventoryProxy {
    private final InventoryHolder holder;
    private final InventoryType type;
    private final Component title;
    private final String titleString;
    private final ItemStack[] contents;
    private int maxStackSize = 64;
    private final List<HumanEntity> viewers = new CopyOnWriteArrayList<>();
    private final Inventory bukkit;

    public RineInventory(InventoryHolder holder, InventoryType type, int size, Component title) {
        this.holder = holder;
        this.type = type != null ? type : InventoryType.CHEST;
        this.title = title != null ? title : this.type.defaultTitle();
        this.titleString = RineJson.componentToPlain(this.title);
        this.contents = new ItemStack[Math.max(1, size)];
        this.bukkit = Proxies.implement(Inventory.class, this, RineInventoryProxy.class);
    }

    public Inventory asBukkit() {
        return bukkit;
    }

    @Override
    public RineInventory rineInventoryDelegate() {
        return this;
    }
    public Component titleComponent() { return title; }
    public String titleString() { return titleString; }
    public void addViewer(HumanEntity player) { if (player != null && !viewers.contains(player)) viewers.add(player); }
    public void removeViewer(HumanEntity player) { if (player != null) viewers.remove(player); }

    public int getSize() { return contents.length; }
    public int getMaxStackSize() { return maxStackSize; }
    public void setMaxStackSize(int size) { this.maxStackSize = Math.max(1, size); }
    public ItemStack getItem(int index) { return index >= 0 && index < contents.length ? contents[index] : null; }

    public void setItem(int index, ItemStack item) {
        if (index < 0 || index >= contents.length) return;
        contents[index] = (item == null || item.isEmpty()) ? null : item;
        if (!viewers.isEmpty()) {
            String itemId = (item == null || item.isEmpty()) ? "minecraft:air" : "minecraft:" + item.getType().name().toLowerCase();
            int count = (item == null || item.isEmpty()) ? 0 : item.getAmount();
            String snbt = (item != null && !item.isEmpty() && item.hasItemMeta())
                ? RineServer.SimpleItemMeta.toComponentsSnbt(item.getItemMeta()) : null;
            for (HumanEntity v : viewers) {
                NativeBridge.pushAction(RineJson.action("set_virtual_inventory_slot",
                    "player", v.getName(), "slot", index, "item", itemId, "count", count, "components_snbt", snbt));
            }
        }
    }

    public HashMap<Integer, ItemStack> addItem(ItemStack... items) {
        HashMap<Integer, ItemStack> leftover = new HashMap<>();
        if (items == null) return leftover;
        for (int idx = 0; idx < items.length; idx++) {
            ItemStack item = items[idx];
            if (item == null || item.isEmpty()) continue;
            int remaining = item.getAmount();
            int maxStack = Math.min(maxStackSize, item.getMaxStackSize());
            for (int i = 0; i < contents.length && remaining > 0; i++) {
                ItemStack existing = contents[i];
                if (existing != null && !existing.isEmpty() && existing.isSimilar(item) && existing.getAmount() < maxStack) {
                    int add = Math.min(remaining, maxStack - existing.getAmount());
                    existing.setAmount(existing.getAmount() + add);
                    setItem(i, existing);
                    remaining -= add;
                }
            }
            for (int i = 0; i < contents.length && remaining > 0; i++) {
                if (contents[i] == null || contents[i].isEmpty()) {
                    int put = Math.min(remaining, maxStack);
                    ItemStack stack = item.clone();
                    stack.setAmount(put);
                    setItem(i, stack);
                    remaining -= put;
                }
            }
            if (remaining > 0) {
                ItemStack rem = item.clone();
                rem.setAmount(remaining);
                leftover.put(idx, rem);
            }
        }
        return leftover;
    }

    public HashMap<Integer, ItemStack> removeItem(ItemStack... items) {
        HashMap<Integer, ItemStack> notRemoved = new HashMap<>();
        if (items == null) return notRemoved;
        for (int idx = 0; idx < items.length; idx++) {
            ItemStack req = items[idx];
            if (req == null || req.isEmpty()) continue;
            int toRemove = req.getAmount();
            for (int i = 0; i < contents.length && toRemove > 0; i++) {
                ItemStack slot = contents[i];
                if (slot != null && slot.isSimilar(req)) {
                    int take = Math.min(toRemove, slot.getAmount());
                    int left = slot.getAmount() - take;
                    toRemove -= take;
                    if (left <= 0) setItem(i, null);
                    else {
                        slot.setAmount(left);
                        setItem(i, slot);
                    }
                }
            }
            if (toRemove > 0) {
                ItemStack rem = req.clone();
                rem.setAmount(toRemove);
                notRemoved.put(idx, rem);
            }
        }
        return notRemoved;
    }

    public HashMap<Integer, ItemStack> removeItemAnySlot(ItemStack... items) {
        return removeItem(items);
    }

    public ItemStack[] getContents() { return contents.clone(); }

    public void setContents(ItemStack[] items) {
        if (items == null) return;
        for (int i = 0; i < contents.length; i++) {
            setItem(i, i < items.length ? items[i] : null);
        }
    }

    public ItemStack[] getStorageContents() { return getContents(); }
    public void setStorageContents(ItemStack[] items) { setContents(items); }

    public boolean contains(Material material) {
        return material != null && first(material) >= 0;
    }

    public boolean contains(ItemStack item) {
        return item != null && first(item) >= 0;
    }

    public boolean contains(Material material, int amount) {
        if (material == null) return false;
        if (amount <= 0) return true;
        int total = 0;
        for (ItemStack s : contents) {
            if (s != null && s.getType() == material) {
                total += s.getAmount();
                if (total >= amount) return true;
            }
        }
        return false;
    }

    public boolean contains(ItemStack item, int amount) {
        if (item == null) return false;
        if (amount <= 0) return true;
        int count = 0;
        for (ItemStack s : contents) {
            if (s != null && s.equals(item)) {
                count++;
                if (count >= amount) return true;
            }
        }
        return false;
    }

    public boolean containsAtLeast(ItemStack item, int amount) {
        if (item == null) return false;
        if (amount <= 0) return true;
        int total = 0;
        for (ItemStack s : contents) {
            if (s != null && s.isSimilar(item)) {
                total += s.getAmount();
                if (total >= amount) return true;
            }
        }
        return false;
    }

    public HashMap<Integer, ? extends ItemStack> all(Material material) {
        HashMap<Integer, ItemStack> out = new HashMap<>();
        if (material == null) return out;
        for (int i = 0; i < contents.length; i++) {
            if (contents[i] != null && contents[i].getType() == material) out.put(i, contents[i]);
        }
        return out;
    }

    public HashMap<Integer, ? extends ItemStack> all(ItemStack item) {
        HashMap<Integer, ItemStack> out = new HashMap<>();
        if (item == null) return out;
        for (int i = 0; i < contents.length; i++) {
            if (contents[i] != null && contents[i].equals(item)) out.put(i, contents[i]);
        }
        return out;
    }

    public int first(Material material) {
        if (material == null) return -1;
        for (int i = 0; i < contents.length; i++) {
            if (contents[i] != null && contents[i].getType() == material) return i;
        }
        return -1;
    }

    public int first(ItemStack item) {
        if (item == null) return -1;
        for (int i = 0; i < contents.length; i++) {
            if (contents[i] != null && contents[i].isSimilar(item)) return i;
        }
        return -1;
    }

    public int firstEmpty() {
        for (int i = 0; i < contents.length; i++) {
            if (contents[i] == null || contents[i].isEmpty()) return i;
        }
        return -1;
    }

    public boolean isEmpty() {
        for (ItemStack s : contents) {
            if (s != null && !s.isEmpty()) return false;
        }
        return true;
    }

    public void remove(Material material) {
        if (material == null) return;
        for (int i = 0; i < contents.length; i++) {
            if (contents[i] != null && contents[i].getType() == material) setItem(i, null);
        }
    }

    public void remove(ItemStack item) {
        if (item == null) return;
        for (int i = 0; i < contents.length; i++) {
            if (contents[i] != null && contents[i].equals(item)) setItem(i, null);
        }
    }

    public void clear(int index) { setItem(index, null); }

    public void clear() {
        for (int i = 0; i < contents.length; i++) setItem(i, null);
    }

    public int close() {
        int count = 0;
        for (HumanEntity v : new ArrayList<>(viewers)) {
            v.closeInventory();
            count++;
        }
        return count;
    }

    public List<HumanEntity> getViewers() { return Collections.unmodifiableList(viewers); }
    public InventoryType getType() { return type; }
    public InventoryHolder getHolder() { return holder; }
    public InventoryHolder getHolder(boolean useSnapshot) { return holder; }
    public ListIterator<ItemStack> iterator() { return Arrays.asList(contents).listIterator(); }
    public ListIterator<ItemStack> iterator(int index) { return Arrays.asList(contents).listIterator(index); }
    public Location getLocation() { return null; }

    public static RineInventory unwrap(Inventory inv) {
        return (inv instanceof RineInventoryProxy p) ? p.rineInventoryDelegate() : null;
    }
}
