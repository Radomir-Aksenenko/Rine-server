package net.minecraft.commands.arguments;

import com.mojang.brigadier.StringReader;
import com.mojang.brigadier.arguments.ArgumentType;
import com.mojang.brigadier.exceptions.CommandSyntaxException;

import java.util.Arrays;
import java.util.Collection;

/** Vanilla 26.3 `net.minecraft.commands.arguments.EntityArgument`. */
public class EntityArgument implements ArgumentType<Object> {
    private static final Collection<String> EXAMPLES = Arrays.asList("Player", "0123", "@e", "@e[type=foo]", "dd12be42-52a9-4a91-a8a1-11c01849e498");

    private final boolean single;
    private final boolean playersOnly;

    private EntityArgument(boolean single, boolean playersOnly) {
        this.single = single;
        this.playersOnly = playersOnly;
    }

    public static EntityArgument entity() {
        return new EntityArgument(true, false);
    }

    public static EntityArgument entities() {
        return new EntityArgument(false, false);
    }

    public static EntityArgument player() {
        return new EntityArgument(true, true);
    }

    public static EntityArgument players() {
        return new EntityArgument(false, true);
    }

    public boolean isSingle() { return single; }
    public boolean isPlayersOnly() { return playersOnly; }

    @Override
    public Object parse(StringReader reader) throws CommandSyntaxException {
        int start = reader.getCursor();
        if (reader.canRead() && reader.peek() == '@') {
            reader.skip();
            if (reader.canRead()) reader.skip();
            if (reader.canRead() && reader.peek() == '[') {
                int depth = 0;
                while (reader.canRead()) {
                    char c = reader.read();
                    if (c == '[') depth++;
                    else if (c == ']' && --depth <= 0) break;
                }
            }
            return reader.getString().substring(start, reader.getCursor());
        }
        return reader.readUnquotedString();
    }

    @Override
    public Collection<String> getExamples() {
        return EXAMPLES;
    }
}
