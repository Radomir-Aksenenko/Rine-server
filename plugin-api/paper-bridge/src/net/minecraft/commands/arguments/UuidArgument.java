package net.minecraft.commands.arguments;

import com.mojang.brigadier.StringReader;
import com.mojang.brigadier.arguments.ArgumentType;
import com.mojang.brigadier.exceptions.CommandSyntaxException;

import java.util.Collection;
import java.util.List;
import java.util.UUID;

/** Vanilla 26.3 `net.minecraft.commands.arguments.UuidArgument`. */
public class UuidArgument implements ArgumentType<UUID> {
    private static final Collection<String> EXAMPLES = List.of("dd12be42-52a9-4a91-a8a1-11c01849e498");

    public static UuidArgument uuid() {
        return new UuidArgument();
    }

    @Override
    public UUID parse(StringReader reader) throws CommandSyntaxException {
        String s = reader.readUnquotedString();
        try {
            return UUID.fromString(s);
        } catch (IllegalArgumentException e) {
            throw CommandSyntaxException.BUILT_IN_EXCEPTIONS.dispatcherParseException().createWithContext(reader, "Invalid UUID: " + s);
        }
    }

    @Override
    public Collection<String> getExamples() {
        return EXAMPLES;
    }
}
