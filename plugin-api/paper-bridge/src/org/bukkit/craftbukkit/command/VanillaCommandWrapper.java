package org.bukkit.craftbukkit.command;

import net.minecraft.commands.CommandSourceStack;
import org.bukkit.command.CommandSender;
import rine.paper.RineLifecycleEventManager;

/**
 * CraftBukkit {@code VanillaCommandWrapper} helper exposing {@link #getListener(CommandSender)}.
 */
public final class VanillaCommandWrapper {
    private VanillaCommandWrapper() {}

    public static CommandSourceStack getListener(CommandSender sender) {
        return RineLifecycleEventManager.createSourceStack(sender);
    }
}
