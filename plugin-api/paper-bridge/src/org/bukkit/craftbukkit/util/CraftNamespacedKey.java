package org.bukkit.craftbukkit.util;

import net.minecraft.resources.ResourceLocation;
import org.bukkit.NamespacedKey;

/** CraftBukkit `CraftNamespacedKey` bridge between Bukkit `NamespacedKey` and NMS `ResourceLocation`. */
public final class CraftNamespacedKey {
    private CraftNamespacedKey() {}

    public static NamespacedKey fromMinecraft(ResourceLocation minecraft) {
        return new NamespacedKey(minecraft.getNamespace(), minecraft.getPath());
    }

    public static ResourceLocation toMinecraft(NamespacedKey key) {
        return new ResourceLocation(key.getNamespace(), key.getKey());
    }

    public static NamespacedKey fromStringOrNull(String string) {
        if (string == null || string.isEmpty()) return null;
        return fromMinecraft(ResourceLocation.parse(string));
    }
}
