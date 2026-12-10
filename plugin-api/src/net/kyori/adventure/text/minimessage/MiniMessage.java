package net.kyori.adventure.text.minimessage;

import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.NamedTextColor;

/** Lightweight MiniMessage parser supporting common color tags. */
public final class MiniMessage {
    private static final MiniMessage INSTANCE = new MiniMessage();
    public static MiniMessage miniMessage() { return INSTANCE; }

    public Component deserialize(String input) {
        if (input == null) return Component.empty();
        String s = input;
        NamedTextColor color = null;
        for (NamedTextColor c : NamedTextColor.values()) {
            String tag = "<" + c.name().toLowerCase() + ">";
            if (s.startsWith(tag)) {
                color = c;
                s = s.substring(tag.length()).replace("</" + c.name().toLowerCase() + ">", "");
                break;
            }
        }
        return color == null ? Component.text(s) : Component.text(s, color);
    }
}
