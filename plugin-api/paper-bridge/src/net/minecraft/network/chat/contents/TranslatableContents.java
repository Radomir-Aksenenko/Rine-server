package net.minecraft.network.chat.contents;

import net.minecraft.network.chat.ComponentContents;

/** Vanilla 26.3 `net.minecraft.network.chat.contents.TranslatableContents`. */
public class TranslatableContents implements ComponentContents {
    public static final Object[] NO_ARGS = new Object[0];

    private final String key;
    private final String fallback;
    private final Object[] args;

    public TranslatableContents(String key) {
        this(key, null, NO_ARGS);
    }

    public TranslatableContents(String key, String fallback, Object[] args) {
        this.key = key == null ? "" : key;
        this.fallback = fallback;
        this.args = args == null ? NO_ARGS : args;
    }

    public String getKey() {
        return key;
    }

    public String getFallback() {
        return fallback;
    }

    public Object[] getArgs() {
        return args;
    }
}
