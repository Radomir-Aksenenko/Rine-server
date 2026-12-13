package org.bukkit.craftbukkit.util;

import net.minecraft.network.chat.Component;

/**
 * CraftBukkit {@code CraftChatMessage} bridge converting between JSON / plain text and NMS
 * {@link Component}.
 */
public final class CraftChatMessage {
    private CraftChatMessage() {}

    public static Component fromJSON(String jsonMessage) {
        return Component.fromJson(jsonMessage);
    }

    public static Component fromJSONOrNull(String jsonMessage) {
        if (jsonMessage == null || jsonMessage.isEmpty()) {
            return null;
        }
        try {
            return Component.fromJson(jsonMessage);
        } catch (Throwable ignored) {
            return null;
        }
    }

    public static Component fromStringOrNull(String message) {
        if (message == null || message.isEmpty()) {
            return null;
        }
        return Component.literal(message);
    }

    public static String toJSON(Component component) {
        return component != null ? component.toJson() : "{\"text\":\"\"}";
    }
}
