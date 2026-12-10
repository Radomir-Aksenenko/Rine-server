package org.bukkit.inventory;

public class Inventory {
    private final ItemStack[] contents;
    private final String title;

    public Inventory(int size, String title) {
        this.contents = new ItemStack[size];
        this.title = title == null ? "" : title;
    }

    public int getSize() { return contents.length; }
    public String getTitle() { return title; }
    public ItemStack getItem(int slot) { return slot >= 0 && slot < contents.length ? contents[slot] : null; }
    public void setItem(int slot, ItemStack item) { if (slot >= 0 && slot < contents.length) contents[slot] = item; }
    public ItemStack[] getContents() { return contents.clone(); }
    public void clear() { for (int i = 0; i < contents.length; i++) contents[i] = null; }
}
