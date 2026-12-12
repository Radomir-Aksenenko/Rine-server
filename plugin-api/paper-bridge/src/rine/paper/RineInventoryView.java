package rine.paper;

import net.kyori.adventure.text.Component;
import org.bukkit.entity.HumanEntity;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryView;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.MenuType;

/**
 * Full Bukkit/Paper `InventoryView` implementation mapping raw window slots cleanly between
 * top virtual GUI / crafting inventory and bottom player inventory.
 */
public final class RineInventoryView {
    private final Inventory top;
    private final Inventory bottom;
    private final HumanEntity player;
    private final InventoryType type;
    private final Component title;
    private String titleStr;
    private final String originalTitle;
    private final InventoryView bukkit;

    public RineInventoryView(Inventory top, Inventory bottom, HumanEntity player, InventoryType type, Component title) {
        this.top = top;
        this.bottom = bottom;
        this.player = player;
        this.type = type != null ? type : (top != null ? top.getType() : InventoryType.CHEST);
        this.title = title != null ? title : this.type.defaultTitle();
        this.titleStr = RineJson.componentToPlain(this.title);
        this.originalTitle = this.titleStr;
        this.bukkit = Proxies.implement(InventoryView.class, this);
    }

    public InventoryView asBukkit() { return bukkit; }
    public Inventory getTopInventory() { return top; }
    public Inventory getBottomInventory() { return bottom; }
    public HumanEntity getPlayer() { return player; }
    public InventoryType getType() { return type; }
    public Component title() { return title; }
    public String getTitle() { return titleStr; }
    public String getOriginalTitle() { return originalTitle; }
    public void setTitle(String title) { this.titleStr = title == null ? "" : title; }
    public MenuType getMenuType() { return type.getMenuType(); }

    public int countSlots() {
        return (top != null ? top.getSize() : 0) + (bottom != null ? bottom.getSize() : 0);
    }

    public Inventory getInventory(int rawSlot) {
        if (rawSlot == InventoryView.OUTSIDE || rawSlot < 0) return null;
        if (type == InventoryType.CRAFTING) {
            if (rawSlot <= 4) return top;
            return rawSlot <= 45 ? bottom : null;
        }
        int topSize = top != null ? top.getSize() : 0;
        return rawSlot < topSize ? top : bottom;
    }

    public int convertSlot(int rawSlot) {
        if (rawSlot < 0) return rawSlot;
        if (type == InventoryType.CRAFTING) {
            if (rawSlot <= 4) return rawSlot;
            if (rawSlot <= 8) return 39 - (rawSlot - 5);
            if (rawSlot <= 35) return rawSlot;
            if (rawSlot <= 44) return rawSlot - 36;
            if (rawSlot == 45) return 40;
            return rawSlot;
        }
        int topSize = top != null ? top.getSize() : 0;
        if (rawSlot < topSize) return rawSlot;
        int bottomRaw = rawSlot - topSize;
        // Player storage (0..26 -> slots 9..35) then hotbar (27..35 -> slots 0..8)
        if (bottomRaw >= 27 && bottomRaw < 36) return bottomRaw - 27;
        if (bottomRaw >= 0 && bottomRaw < 27) return bottomRaw + 9;
        return bottomRaw;
    }

    public InventoryType.SlotType getSlotType(int rawSlot) {
        if (rawSlot == InventoryView.OUTSIDE || rawSlot < 0) return InventoryType.SlotType.OUTSIDE;
        if (type == InventoryType.CRAFTING) {
            if (rawSlot == 0) return InventoryType.SlotType.RESULT;
            if (rawSlot <= 4) return InventoryType.SlotType.CRAFTING;
            if (rawSlot <= 8) return InventoryType.SlotType.ARMOR;
            if (rawSlot <= 35) return InventoryType.SlotType.CONTAINER;
            if (rawSlot <= 45) return InventoryType.SlotType.QUICKBAR;
            return InventoryType.SlotType.OUTSIDE;
        }
        int topSize = top != null ? top.getSize() : 0;
        if (rawSlot < topSize) {
            return InventoryType.SlotType.CONTAINER;
        }
        int bottomRaw = rawSlot - topSize;
        if (bottomRaw >= 27 && bottomRaw < 36) return InventoryType.SlotType.QUICKBAR;
        return InventoryType.SlotType.CONTAINER;
    }

    public ItemStack getItem(int rawSlot) {
        Inventory inv = getInventory(rawSlot);
        if (inv == null) return null;
        return inv.getItem(convertSlot(rawSlot));
    }

    public void setItem(int rawSlot, ItemStack item) {
        Inventory inv = getInventory(rawSlot);
        if (inv == null) return;
        inv.setItem(convertSlot(rawSlot), item);
    }

    public ItemStack getCursor() { return player.getItemOnCursor(); }
    public void setCursor(ItemStack item) { player.setItemOnCursor(item); }
    public void open() { if (top != null) player.openInventory(top); }
    public void close() { player.closeInventory(); }
    public boolean setProperty(InventoryView.Property prop, int value) { return false; }
}
