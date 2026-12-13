package net.minecraft.commands;

import com.mojang.brigadier.exceptions.CommandSyntaxException;
import com.mojang.brigadier.exceptions.SimpleCommandExceptionType;
import net.kyori.adventure.text.ComponentLike;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.phys.Vec3;
import org.bukkit.Location;
import org.bukkit.command.CommandSender;
import org.bukkit.craftbukkit.CraftWorld;
import org.bukkit.craftbukkit.entity.CraftEntity;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Player;

/**
 * Vanilla 26.3 {@code net.minecraft.commands.CommandSourceStack} implementing Paper's
 * {@link io.papermc.paper.command.brigadier.CommandSourceStack}.
 */
public class CommandSourceStack implements io.papermc.paper.command.brigadier.CommandSourceStack {
    public static final SimpleCommandExceptionType ERROR_NOT_PLAYER =
        new SimpleCommandExceptionType(() -> "Not a player");
    public static final SimpleCommandExceptionType ERROR_NOT_ENTITY =
        new SimpleCommandExceptionType(() -> "Not an entity");

    private final CommandSender sender;
    private final Entity executor;
    private final Location location;
    public boolean bypassSelectorPermissions = false;

    public CommandSourceStack(CommandSender sender, Entity executor, Location location) {
        this.sender = sender;
        this.executor = executor;
        this.location = location;
    }

    @Override
    public Location getLocation() {
        return location != null ? location.clone() : null;
    }

    @Override
    public CommandSender getSender() {
        return sender;
    }

    public CommandSender getBukkitSender() {
        return sender;
    }

    @Override
    public Entity getExecutor() {
        return executor;
    }

    @Override
    public Player getPlayerOrThrow() throws CommandSyntaxException {
        if (executor instanceof Player p) return p;
        if (sender instanceof Player p) return p;
        throw ERROR_NOT_PLAYER.create();
    }

    @Override
    public Entity getEntityOrThrow() throws CommandSyntaxException {
        if (executor != null) return executor;
        if (sender instanceof Entity e) return e;
        throw ERROR_NOT_ENTITY.create();
    }

    @Override
    public CommandSourceStack withLocation(Location loc) {
        return new CommandSourceStack(sender, executor, loc != null ? loc : location);
    }

    @Override
    public CommandSourceStack withExecutor(Entity exec) {
        return new CommandSourceStack(sender, exec, exec != null ? exec.getLocation() : location);
    }

    @Override
    public void sendReply(ComponentLike message) {
        if (message != null && sender != null) sender.sendMessage(message.asComponent());
    }

    @Override
    public void sendSuccess(ComponentLike message, boolean broadcastToOps) {
        if (message != null && sender != null) sender.sendMessage(message.asComponent());
    }

    @Override
    public void sendFailure(ComponentLike message) {
        if (message != null && sender != null) sender.sendMessage(message.asComponent());
    }

    public MinecraftServer getServer() {
        return MinecraftServer.getServer();
    }

    public ServerLevel getLevel() {
        if (location != null && location.getWorld() instanceof CraftWorld cw) {
            return cw.getHandle();
        }
        return MinecraftServer.getServer().overworld();
    }

    public Vec3 getPosition() {
        if (location == null) return Vec3.ZERO;
        return new Vec3(location.getX(), location.getY(), location.getZ());
    }

    public net.minecraft.world.entity.Entity getEntity() {
        if (executor instanceof CraftEntity ce) return ce.getHandle();
        if (sender instanceof CraftEntity ce) return ce.getHandle();
        return null;
    }

    public net.minecraft.world.entity.Entity getEntityOrException() throws CommandSyntaxException {
        net.minecraft.world.entity.Entity e = getEntity();
        if (e == null) throw ERROR_NOT_ENTITY.create();
        return e;
    }

    public ServerPlayer getPlayer() {
        if (executor instanceof CraftPlayer cp) return cp.getHandle();
        if (sender instanceof CraftPlayer cp) return cp.getHandle();
        return null;
    }

    public ServerPlayer getPlayerOrException() throws CommandSyntaxException {
        ServerPlayer sp = getPlayer();
        if (sp == null) throw ERROR_NOT_PLAYER.create();
        return sp;
    }

    public boolean hasPermission(int level) {
        return level <= 0 || (sender != null && sender.isOp());
    }
}
