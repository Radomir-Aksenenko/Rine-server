package net.minecraft.world.item;

import net.minecraft.nbt.CompoundTag;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;
import org.bukkit.inventory.meta.ItemMeta;

/** Vanilla-compatible `net.minecraft.world.item.ItemStack` bridged with `CraftItemStack`. */
public class ItemStack {
    // Keep OPTIONAL_STREAM_CODEC as the first StreamCodec static field (index 0) for PacketEvents SpigotReflectionUtil.
    public static final StreamCodec<RegistryFriendlyByteBuf, ItemStack> OPTIONAL_STREAM_CODEC = new StreamCodec<>() {
        @Override
        public ItemStack decode(RegistryFriendlyByteBuf buf) {
            int count = buf.readVarInt();
            if (count <= 0) {
                return EMPTY;
            }
            int itemId = buf.readVarInt();
            int addedCount = buf.readVarInt();
            int removedCount = buf.readVarInt();
            if (addedCount > 0 || removedCount > 0) {
                throw new UnsupportedOperationException("Non-empty DataComponentPatch in ItemStack decode");
            }
            return new ItemStack(Item.byId(itemId), count);
        }

        @Override
        public void encode(RegistryFriendlyByteBuf buf, ItemStack stack) {
            if (stack == null || stack.isEmpty()) {
                buf.writeVarInt(0);
                return;
            }
            buf.writeVarInt(stack.getCount());
            buf.writeVarInt(Item.getId(stack.getItem()));
            buf.writeVarInt(0);
            buf.writeVarInt(0);
        }
    };

    public static final StreamCodec<RegistryFriendlyByteBuf, ItemStack> STREAM_CODEC = OPTIONAL_STREAM_CODEC;

    public static final ItemStack EMPTY = new ItemStack(Item.byId("minecraft:air"), 0);

    private final Item item;
    private int count;
    private CompoundTag customData;
    private ItemMeta bukkitMeta;

    public ItemStack(net.minecraft.world.level.ItemLike item) {
        this(item != null ? item.asItem() : null, 1);
    }

    public ItemStack(net.minecraft.world.level.ItemLike item, int count) {
        this(item != null ? item.asItem() : null, count);
    }

    public ItemStack(Item item) {
        this(item, 1);
    }

    public ItemStack(Item item, int count) {
        this.item = item == null ? Item.byId("minecraft:air") : item;
        this.count = Math.max(0, count);
    }

    public Item getItem() { return item; }
    public int getCount() { return count; }
    public void setCount(int count) { this.count = Math.max(0, count); }
    public boolean isEmpty() { return this == EMPTY || count <= 0 || item.getRegistryName().equals("minecraft:air"); }

    public CompoundTag getTag() { return customData; }
    public CompoundTag getOrCreateTag() {
        if (customData == null) customData = new CompoundTag();
        return customData;
    }
    public void setTag(CompoundTag tag) { this.customData = tag; }

    public ItemMeta getBukkitMeta() { return bukkitMeta; }
    public void setBukkitMeta(ItemMeta meta) { this.bukkitMeta = meta; }

    public ItemStack copy() {
        if (isEmpty()) return EMPTY;
        ItemStack cp = new ItemStack(item, count);
        if (customData != null) cp.customData = customData.copy();
        if (bukkitMeta != null) cp.bukkitMeta = bukkitMeta.clone();
        return cp;
    }

    @Override
    public boolean equals(Object o) {
        if (this == o) return true;
        if (!(o instanceof ItemStack other)) return false;
        if (this.isEmpty() && other.isEmpty()) return true;
        return count == other.count
            && item.getRegistryName().equals(other.item.getRegistryName())
            && java.util.Objects.equals(bukkitMeta, other.bukkitMeta);
    }

    @Override
    public int hashCode() {
        if (isEmpty()) return 0;
        return java.util.Objects.hash(item.getRegistryName(), count, bukkitMeta);
    }
}
