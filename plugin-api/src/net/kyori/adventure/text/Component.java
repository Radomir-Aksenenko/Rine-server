package net.kyori.adventure.text;

import java.util.ArrayList;
import java.util.Collections;
import java.util.EnumSet;
import java.util.List;
import java.util.Set;

/** Minimal Kyori Adventure Component API compatible with Paper plugins and Rine JSON Text wire. */
public interface Component {
    static TextComponent text(String content) {
        return new TextComponent(content, null, EnumSet.noneOf(TextDecoration.class), Collections.emptyList());
    }

    static TextComponent text(String content, NamedTextColor color) {
        return new TextComponent(content, color, EnumSet.noneOf(TextDecoration.class), Collections.emptyList());
    }

    static TextComponent empty() {
        return text("");
    }

    String content();
    NamedTextColor color();
    Set<TextDecoration> decorations();
    List<Component> children();
    Component append(Component child);
    Component color(NamedTextColor color);
    Component decorate(TextDecoration decoration);
    String toJson();
}
