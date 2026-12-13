package net.minecraft.network.chat.contents;

import net.minecraft.network.chat.ComponentContents;

/** Vanilla 26.3 `net.minecraft.network.chat.contents.PlainTextContents`. */
public record PlainTextContents(String text) implements ComponentContents {
    public static final PlainTextContents EMPTY = new PlainTextContents("");
}
