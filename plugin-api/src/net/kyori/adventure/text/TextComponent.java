package net.kyori.adventure.text;

import java.util.ArrayList;
import java.util.Collections;
import java.util.EnumSet;
import java.util.List;
import java.util.Set;

public final class TextComponent implements Component {
    private final String content;
    private final NamedTextColor color;
    private final Set<TextDecoration> decorations;
    private final List<Component> children;

    public TextComponent(String content, NamedTextColor color, Set<TextDecoration> decorations, List<Component> children) {
        this.content = content == null ? "" : content;
        this.color = color;
        this.decorations = decorations == null ? EnumSet.noneOf(TextDecoration.class) : EnumSet.copyOf(decorations);
        this.children = children == null ? Collections.emptyList() : Collections.unmodifiableList(new ArrayList<>(children));
    }

    @Override public String content() { return content; }
    @Override public NamedTextColor color() { return color; }
    @Override public Set<TextDecoration> decorations() { return Collections.unmodifiableSet(decorations); }
    @Override public List<Component> children() { return children; }

    @Override
    public Component append(Component child) {
        List<Component> next = new ArrayList<>(children);
        if (child != null) next.add(child);
        return new TextComponent(content, color, decorations, next);
    }

    @Override
    public Component color(NamedTextColor color) {
        return new TextComponent(content, color, decorations, children);
    }

    @Override
    public Component decorate(TextDecoration decoration) {
        Set<TextDecoration> next = EnumSet.copyOf(decorations);
        if (decoration != null) next.add(decoration);
        return new TextComponent(content, color, next, children);
    }

    @Override
    public String toJson() {
        StringBuilder sb = new StringBuilder();
        sb.append("{\"text\":\"").append(escape(content)).append("\"");
        if (color != null) sb.append(",\"color\":\"").append(color.name().toLowerCase()).append("\"");
        for (TextDecoration d : decorations) {
            sb.append(",\"").append(d.name().toLowerCase()).append("\":true");
        }
        if (!children.isEmpty()) {
            sb.append(",\"extra\":[");
            for (int i = 0; i < children.size(); i++) {
                if (i > 0) sb.append(',');
                sb.append(children.get(i).toJson());
            }
            sb.append(']');
        }
        sb.append('}');
        return sb.toString();
    }

    private static String escape(String s) {
        return s.replace("\\", "\\\\").replace("\"", "\\\"").replace("\n", "\\n");
    }
}
