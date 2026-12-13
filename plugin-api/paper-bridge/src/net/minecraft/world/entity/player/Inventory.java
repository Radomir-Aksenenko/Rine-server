package net.minecraft.world.entity.player;

import net.minecraft.core.NonNullList;
import net.minecraft.world.item.ItemStack;

import java.util.List;

/** Vanilla 26.3 `net.minecraft.world.entity.player.Inventory`. */
public class Inventory {
    private final Player player;
    private final NonNullList<ItemStack> items = NonNullList.withSize(41, ItemStack.EMPTY);

    public Inventory(Player player) {
        this.player = player;
    }

    public Player getPlayer() { return player; }

    public List<ItemStack> getContents() {
        return items;
    }
}
