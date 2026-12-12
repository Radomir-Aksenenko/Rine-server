package rine.paper;

import com.mojang.brigadier.CommandDispatcher;
import com.mojang.brigadier.ParseResults;
import com.mojang.brigadier.arguments.StringArgumentType;
import com.mojang.brigadier.builder.LiteralArgumentBuilder;
import com.mojang.brigadier.suggestion.Suggestion;
import com.mojang.brigadier.suggestion.Suggestions;
import com.mojang.brigadier.tree.LiteralCommandNode;
import io.papermc.paper.command.brigadier.BasicCommand;
import io.papermc.paper.command.brigadier.CommandRegistrationFlag;
import io.papermc.paper.command.brigadier.CommandSourceStack;
import io.papermc.paper.command.brigadier.Commands;
import io.papermc.paper.plugin.configuration.PluginMeta;
import io.papermc.paper.plugin.lifecycle.event.LifecycleEventManager;
import io.papermc.paper.plugin.lifecycle.event.LifecycleEventOwner;
import io.papermc.paper.plugin.lifecycle.event.handler.LifecycleEventHandler;
import io.papermc.paper.plugin.lifecycle.event.handler.configuration.LifecycleEventHandlerConfiguration;
import io.papermc.paper.plugin.lifecycle.event.registrar.ReloadableRegistrarEvent;
import io.papermc.paper.plugin.lifecycle.event.types.RineLifecycleEventTypeProvider;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.ComponentLike;
import org.bukkit.Location;
import org.bukkit.command.Command;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Player;
import org.bukkit.plugin.Plugin;
import rine.api.Log;

import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.Comparator;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.function.Consumer;

/**
 * Real Paper 26.3 `LifecycleEventManager` and `Commands` registrar.
 * Fires `LifecycleEvents.COMMANDS` handlers for both `BootstrapContext` and `JavaPlugin`,
 * bridging Brigadier `LiteralCommandNode`s and `BasicCommand`s into `SimpleCommandMap` and `Host`.
 */
@SuppressWarnings({"unchecked", "rawtypes"})
public final class RineLifecycleEventManager<O extends LifecycleEventOwner> implements LifecycleEventManager<O> {
    private static final List<Consumer<String>> COMMAND_HOOKS = new CopyOnWriteArrayList<>();

    public static void addCommandRegisteredHook(Consumer<String> hook) {
        if (hook != null) COMMAND_HOOKS.add(hook);
    }

    private static void notifyCommandRegistered(String name) {
        if (name == null || name.isBlank()) return;
        for (Consumer<String> h : COMMAND_HOOKS) {
            try {
                h.accept(name.toLowerCase());
            } catch (Throwable ignored) {}
        }
    }

    private final O owner;
    private final String fallbackPrefix;
    private final List<RineLifecycleEventTypeProvider.RineHandlerConfig<O, ?>> handlers = new CopyOnWriteArrayList<>();
    private final Set<RineLifecycleEventTypeProvider.RineHandlerConfig<O, ?>> firedCommands =
        Collections.newSetFromMap(new java.util.IdentityHashMap<>());
    private volatile boolean commandsOpen = false;

    public RineLifecycleEventManager(O owner, String fallbackPrefix) {
        this.owner = owner;
        this.fallbackPrefix = (fallbackPrefix == null || fallbackPrefix.isBlank()) ? "paper" : fallbackPrefix.toLowerCase();
    }

    @Override
    public void registerEventHandler(LifecycleEventHandlerConfiguration<? super O> handlerConfiguration) {
        if (handlerConfiguration instanceof RineLifecycleEventTypeProvider.RineHandlerConfig cfg) {
            handlers.add(cfg);
            if (commandsOpen && "commands".equals(cfg.eventName())) {
                fireSingleCommandHandler(cfg, ReloadableRegistrarEvent.Cause.INITIAL);
            }
        }
    }

    public void fireCommands(ReloadableRegistrarEvent.Cause cause) {
        commandsOpen = true;
        List<RineLifecycleEventTypeProvider.RineHandlerConfig<O, ?>> pending = new ArrayList<>();
        for (var cfg : handlers) {
            if ("commands".equals(cfg.eventName()) && !firedCommands.contains(cfg)) {
                pending.add(cfg);
            }
        }
        pending.sort(Comparator.comparingInt(RineLifecycleEventTypeProvider.RineHandlerConfig::priorityValue));
        for (var cfg : pending) {
            fireSingleCommandHandler(cfg, cause);
        }
    }

    private void fireSingleCommandHandler(RineLifecycleEventTypeProvider.RineHandlerConfig cfg, ReloadableRegistrarEvent.Cause cause) {
        if (!firedCommands.add(cfg)) return;
        RineCommands commands = new RineCommands(owner, fallbackPrefix);
        ReloadableRegistrarEvent<Commands> ev = new ReloadableRegistrarEvent<>() {
            @Override public Commands registrar() { return commands; }
            @Override public ReloadableRegistrarEvent.Cause cause() { return cause; }
        };
        try {
            ((LifecycleEventHandler<ReloadableRegistrarEvent<Commands>>) cfg.handler()).run(ev);
        } catch (Throwable t) {
            Log.error("LifecycleEvents.COMMANDS handler failed for " + fallbackPrefix, t);
        }
    }

    public static CommandSourceStack createSourceStack(CommandSender sender) {
        CommandSender resolved = sender != null ? sender : RineServer.get().getConsoleSender();
        Entity exec = resolved instanceof Entity e ? e : null;
        Location loc = exec != null ? exec.getLocation()
            : new Location(RineServer.get().worldForDim("minecraft:overworld").asBukkit(), 0, 64, 0);
        return createSourceStack(resolved, exec, loc);
    }

    private static CommandSourceStack createSourceStack(CommandSender sender, Entity executor, Location loc) {
        return Proxies.implement(CommandSourceStack.class, new Object() {
            public Location getLocation() { return loc.clone(); }
            public CommandSender getSender() { return sender; }
            public Entity getExecutor() { return executor; }
            public Player getPlayerOrThrow() throws com.mojang.brigadier.exceptions.CommandSyntaxException {
                if (executor instanceof Player p) return p;
                if (sender instanceof Player p) return p;
                throw new com.mojang.brigadier.exceptions.SimpleCommandExceptionType(() -> "Not a player").create();
            }
            public Entity getEntityOrThrow() throws com.mojang.brigadier.exceptions.CommandSyntaxException {
                if (executor != null) return executor;
                if (sender instanceof Entity e) return e;
                throw new com.mojang.brigadier.exceptions.SimpleCommandExceptionType(() -> "Not an entity").create();
            }
            public CommandSourceStack withLocation(Location l) {
                return createSourceStack(sender, executor, l != null ? l : loc);
            }
            public CommandSourceStack withExecutor(Entity e) {
                return createSourceStack(sender, e, e != null ? e.getLocation() : loc);
            }
            public void sendReply(ComponentLike msg) {
                if (msg != null) sender.sendMessage(msg.asComponent());
            }
            public void sendSuccess(ComponentLike msg, boolean broadcastToOps) {
                if (msg != null) sender.sendMessage(msg.asComponent());
            }
            public void sendFailure(ComponentLike msg) {
                if (msg != null) sender.sendMessage(msg.asComponent());
            }
        });
    }

    public static final class RineCommands implements Commands {
        private final LifecycleEventOwner owner;
        private final String fallbackPrefix;
        private final CommandDispatcher<CommandSourceStack> dispatcher = new CommandDispatcher<>();

        public RineCommands(LifecycleEventOwner owner, String fallbackPrefix) {
            this.owner = owner;
            this.fallbackPrefix = fallbackPrefix;
        }

        @Override
        public CommandDispatcher<CommandSourceStack> getDispatcher() {
            return dispatcher;
        }

        @Override
        public Set<String> register(LiteralCommandNode<CommandSourceStack> node, String description, Collection<String> aliases) {
            return register(resolveMeta(), node, description, aliases);
        }

        @Override
        public Set<String> register(PluginMeta pluginMeta, LiteralCommandNode<CommandSourceStack> node, String description, Collection<String> aliases) {
            return registerWithFlags(pluginMeta, node, description, aliases, Collections.emptySet());
        }

        @Override
        public Set<String> registerWithFlags(
            PluginMeta pluginMeta,
            LiteralCommandNode<CommandSourceStack> node,
            String description,
            Collection<String> aliases,
            Set<CommandRegistrationFlag> flags
        ) {
            if (node == null) return Collections.emptySet();
            dispatcher.getRoot().addChild(node);
            String label = node.getLiteral();
            List<String> aliasList = aliases == null ? List.of() : new ArrayList<>(aliases);
            for (String al : aliasList) {
                if (al != null && !al.isBlank() && !al.equalsIgnoreCase(label)) {
                    LiteralCommandNode<CommandSourceStack> redirect = Commands.literal(al).redirect(node).build();
                    dispatcher.getRoot().addChild(redirect);
                }
            }
            String prefix = pluginMeta != null && pluginMeta.getName() != null
                ? pluginMeta.getName().toLowerCase() : fallbackPrefix;
            Command cmd = new Command(label, description == null ? "" : description, "/" + label, aliasList) {
                @Override
                public boolean execute(CommandSender sender, String commandLabel, String[] args) {
                    String full = args.length == 0 ? label : label + " " + String.join(" ", args);
                    CommandSourceStack css = createSourceStack(sender);
                    try {
                        dispatcher.execute(full, css);
                    } catch (com.mojang.brigadier.exceptions.CommandSyntaxException e) {
                        sender.sendMessage(Component.text(e.getMessage()));
                    } catch (Throwable t) {
                        Log.error("Brigadier command /" + commandLabel + " threw", t);
                    }
                    return true;
                }

                @Override
                public List<String> tabComplete(CommandSender sender, String alias, String[] args) {
                    String full = args.length == 0 ? label + " " : label + " " + String.join(" ", args);
                    CommandSourceStack css = createSourceStack(sender);
                    try {
                        ParseResults<CommandSourceStack> parsed = dispatcher.parse(full, css);
                        Suggestions sugs = dispatcher.getCompletionSuggestions(parsed).join();
                        List<String> out = new ArrayList<>();
                        for (Suggestion s : sugs.getList()) out.add(s.getText());
                        return out;
                    } catch (Throwable t) {
                        return Collections.emptyList();
                    }
                }
            };
            return registerIntoMap(prefix, label, aliasList, cmd);
        }

        @Override
        public Set<String> register(String label, String description, Collection<String> aliases, BasicCommand basicCommand) {
            return register(resolveMeta(), label, description, aliases, basicCommand);
        }

        @Override
        public Set<String> register(PluginMeta pluginMeta, String label, String description, Collection<String> aliases, BasicCommand basicCommand) {
            if (label == null || label.isBlank() || basicCommand == null) return Collections.emptySet();
            List<String> aliasList = aliases == null ? List.of() : new ArrayList<>(aliases);
            String prefix = pluginMeta != null && pluginMeta.getName() != null
                ? pluginMeta.getName().toLowerCase() : fallbackPrefix;

            LiteralArgumentBuilder<CommandSourceStack> lit = Commands.literal(label)
                .requires(css -> basicCommand.canUse(css.getSender()))
                .executes(ctx -> {
                    basicCommand.execute(ctx.getSource(), new String[0]);
                    return 1;
                })
                .then(Commands.argument("args", StringArgumentType.greedyString())
                    .suggests((ctx, builder) -> {
                        String raw = builder.getRemaining();
                        String[] args = raw.isEmpty() ? new String[0] : raw.split("\\s+", -1);
                        for (String s : basicCommand.suggest(ctx.getSource(), args)) {
                            builder.suggest(s);
                        }
                        return builder.buildFuture();
                    })
                    .executes(ctx -> {
                        String raw = StringArgumentType.getString(ctx, "args");
                        String[] args = raw.isEmpty() ? new String[0] : raw.split("\\s+");
                        basicCommand.execute(ctx.getSource(), args);
                        return 1;
                    }));
            dispatcher.register(lit);

            Command cmd = new Command(label, description == null ? "" : description, "/" + label, aliasList) {
                @Override
                public boolean execute(CommandSender sender, String commandLabel, String[] args) {
                    if (!basicCommand.canUse(sender)) {
                        sender.sendMessage(Component.text("You do not have permission to use this command."));
                        return true;
                    }
                    try {
                        basicCommand.execute(createSourceStack(sender), args);
                    } catch (com.mojang.brigadier.exceptions.CommandSyntaxException e) {
                        sender.sendMessage(Component.text(e.getMessage()));
                    } catch (Throwable t) {
                        Log.error("BasicCommand /" + commandLabel + " threw", t);
                    }
                    return true;
                }

                @Override
                public List<String> tabComplete(CommandSender sender, String alias, String[] args) {
                    try {
                        return new ArrayList<>(basicCommand.suggest(createSourceStack(sender), args));
                    } catch (Throwable t) {
                        return Collections.emptyList();
                    }
                }
            };
            if (basicCommand.permission() != null) {
                cmd.setPermission(basicCommand.permission());
            }
            return registerIntoMap(prefix, label, aliasList, cmd);
        }

        private PluginMeta resolveMeta() {
            if (owner instanceof Plugin p) return p.getPluginMeta();
            if (owner instanceof io.papermc.paper.plugin.bootstrap.BootstrapContext bc) return bc.getPluginMeta();
            return null;
        }

        private Set<String> registerIntoMap(String prefix, String label, List<String> aliases, Command cmd) {
            RineServer.get().commandMapImpl().register(prefix, cmd);
            Set<String> names = new LinkedHashSet<>();
            names.add(label.toLowerCase());
            notifyCommandRegistered(label);
            for (String al : aliases) {
                if (al != null && !al.isBlank()) {
                    names.add(al.toLowerCase());
                    notifyCommandRegistered(al);
                }
            }
            return Collections.unmodifiableSet(names);
        }
    }
}
