package org.bukkit.inventory;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

public class ItemMeta {
    private String displayName;
    private List<String> lore = new ArrayList<>();
    private Integer customModelData;
    private boolean unbreakable;

    public boolean hasDisplayName() { return displayName != null; }
    public String getDisplayName() { return displayName; }
    public void setDisplayName(String displayName) { this.displayName = displayName; }
    public List<String> getLore() { return Collections.unmodifiableList(lore); }
    public void setLore(List<String> lore) { this.lore = lore == null ? new ArrayList<>() : new ArrayList<>(lore); }
    public boolean hasCustomModelData() { return customModelData != null; }
    public int getCustomModelData() { return customModelData == null ? 0 : customModelData; }
    public void setCustomModelData(Integer data) { this.customModelData = data; }
    public boolean isUnbreakable() { return unbreakable; }
    public void setUnbreakable(boolean unbreakable) { this.unbreakable = unbreakable; }
}
