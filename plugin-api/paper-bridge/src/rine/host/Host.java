package rine.host;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import io.papermc.paper.chat.ChatRenderer;
import io.papermc.paper.event.player.AsyncChatEvent;
import io.papermc.paper.event.player.PlayerCustomClickEvent;
import io.papermc.paper.plugin.bootstrap.BootstrapContext;
import io.papermc.paper.plugin.bootstrap.PluginBootstrap;
import io.papermc.paper.plugin.bootstrap.PluginProviderContext;
import io.papermc.paper.plugin.lifecycle.event.LifecycleEventManager;
import io.papermc.paper.plugin.lifecycle.event.registrar.ReloadableRegistrarEvent;
import io.papermc.paper.plugin.loader.PluginLoader;
import net.kyori.adventure.audience.Audience;
import net.kyori.adventure.chat.SignedMessage;
import net.kyori.adventure.key.Key;
import net.kyori.adventure.nbt.api.BinaryTagHolder;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.logger.slf4j.ComponentLogger;
import net.kyori.adventure.text.serializer.plain.PlainTextComponentSerializer;
import org.bukkit.Bukkit;
import org.bukkit.ExplosionResult;
import org.bukkit.GameMode;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.command.Command;
import org.bukkit.command.CommandSender;
import org.bukkit.command.PluginCommand;
import org.bukkit.damage.DamageSource;
import org.bukkit.damage.DamageType;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Item;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Player;
import org.bukkit.entity.Projectile;
import org.bukkit.event.Cancellable;
import org.bukkit.event.Event;
import org.bukkit.event.HandlerList;
import org.bukkit.event.block.Action;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.block.BlockExplodeEvent;
import org.bukkit.event.block.BlockPlaceEvent;
import org.bukkit.event.block.BlockRedstoneEvent;
import org.bukkit.event.block.SignChangeEvent;
import org.bukkit.event.entity.EntityDamageByEntityEvent;
import org.bukkit.event.entity.EntityDamageEvent;
import org.bukkit.event.entity.EntityDeathEvent;
import org.bukkit.event.entity.EntityDismountEvent;
import org.bukkit.event.entity.EntityExplodeEvent;
import org.bukkit.event.entity.EntityMountEvent;
import org.bukkit.event.entity.EntityPickupItemEvent;
import org.bukkit.event.entity.EntitySpawnEvent;
import org.bukkit.event.entity.PlayerDeathEvent;
import org.bukkit.event.entity.ProjectileHitEvent;
import org.bukkit.event.entity.ProjectileLaunchEvent;
import org.bukkit.event.inventory.ClickType;
import org.bukkit.event.inventory.InventoryAction;
import org.bukkit.event.inventory.InventoryClickEvent;
import org.bukkit.event.inventory.InventoryCloseEvent;
import org.bukkit.event.inventory.InventoryDragEvent;
import org.bukkit.event.inventory.InventoryOpenEvent;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.event.player.AsyncPlayerChatEvent;
import org.bukkit.event.player.AsyncPlayerPreLoginEvent;
import org.bukkit.event.player.PlayerCommandPreprocessEvent;
import org.bukkit.event.player.PlayerDropItemEvent;
import org.bukkit.event.player.PlayerExpChangeEvent;
import org.bukkit.event.player.PlayerGameModeChangeEvent;
import org.bukkit.event.player.PlayerInteractEntityEvent;
import org.bukkit.event.player.PlayerInteractEvent;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.event.player.PlayerLoginEvent;
import org.bukkit.event.player.PlayerMoveEvent;
import org.bukkit.event.player.PlayerPickupItemEvent;
import org.bukkit.event.player.PlayerQuitEvent;
import org.bukkit.event.player.PlayerRegisterChannelEvent;
import org.bukkit.event.player.PlayerRespawnEvent;
import org.bukkit.event.player.PlayerSwapHandItemsEvent;
import org.bukkit.event.player.PlayerTeleportEvent;
import org.bukkit.event.player.PlayerToggleSneakEvent;
import org.bukkit.event.player.PlayerToggleSprintEvent;
import org.bukkit.event.player.PlayerUnregisterChannelEvent;
import org.bukkit.event.server.PluginDisableEvent;
import org.bukkit.event.server.PluginEnableEvent;
import org.bukkit.event.server.ServerCommandEvent;
import org.bukkit.event.server.ServerListPingEvent;
import org.bukkit.event.server.ServerLoadEvent;
import org.bukkit.event.weather.ThunderChangeEvent;
import org.bukkit.event.weather.WeatherChangeEvent;
import org.bukkit.event.world.ChunkLoadEvent;
import org.bukkit.event.world.ChunkUnloadEvent;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryView;
import org.bukkit.inventory.ItemStack;
import org.bukkit.permissions.Permission;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.PluginDescriptionFile;
import org.bukkit.plugin.java.JavaPlugin;
import rine.api.ChatEvent;
import rine.api.CommandEvent;
import rine.api.EventBus;
import rine.api.JoinEvent;
import rine.api.Lifecycle;
import rine.api.Log;
import rine.api.QuitEvent;
import rine.api.Wire;
import rine.paper.NativeBridge;
import rine.paper.Proxies;
import rine.paper.RineEntity;
import rine.paper.RineInventory;
import rine.paper.RineInventoryView;
import rine.paper.RineJson;
import rine.paper.RineLibraryResolver;
import rine.paper.RineLifecycleEventManager;
import rine.paper.RinePersistentDataContainer;
import rine.paper.RinePlayer;
import rine.paper.RinePluginClassLoader;
import rine.paper.RinePluginClasspathBuilder;
import rine.paper.RinePluginLoader;
import rine.paper.RineServer;
import rine.paper.RineWorld;
import rine.paper.nms.RineNettyChannel;
import rine.paper.spi.RineClassLoaderStorage;
import rine.paper.spi.RineInternalAPIBridge;

import java.io.File;
import java.lang.reflect.Constructor;
import java.lang.reflect.Method;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.URL;
import java.net.URLClassLoader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.IdentityHashMap;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;

/**
 * Entry point called from Rust over JNI. Runs on the dedicated `rine-plugin` thread.
 * Supports BOTH official Paper 26.3 / Spigot `JavaPlugin` JARs AND legacy `rine.api.RinePlugin` JARs.
 */
@SuppressWarnings("deprecation")
public final class Host {
    public static final long MASK_CHAT = 1L << 0;
    public static final long MASK_BLOCK_BREAK = 1L << 1;
    public static final long MASK_BLOCK_PLACE = 1L << 2;
    public static final long MASK_COMMAND = 1L << 3;
    public static final long MASK_MOVE = 1L << 4;
    public static final long MASK_INTERACT = 1L << 5;
    public static final long MASK_ENTITY_DAMAGE = 1L << 6;
    public static final long MASK_INVENTORY_CLICK = 1L << 7;
    public static final long MASK_ENTITY_SPAWN = 1L << 8;
    public static final long MASK_EXPLOSION = 1L << 9;
    public static final long MASK_WEATHER_CHANGE = 1L << 10;
    public static final long MASK_CUSTOM_CLICK_ACTION = 1L << 11;
    public static final long MASK_PLAYER_TELEPORT = 1L << 12;
    public static final long MASK_PLAYER_DROP_ITEM = 1L << 13;
    public static final long MASK_PLAYER_GAME_MODE_CHANGE = 1L << 14;
    public static final long MASK_INVENTORY_OPEN = 1L << 15;
    public static final long MASK_SIGN_CHANGE = 1L << 16;
    public static final long MASK_PROJECTILE_LAUNCH = 1L << 17;
    public static final long MASK_PLAYER_PRE_LOGIN = 1L << 18;
    public static final long MASK_PLAYER_LOGIN = 1L << 19;
    public static final long MASK_INTERACT_ENTITY = 1L << 20;
    public static final long MASK_PLAYER_TOGGLE_SNEAK = 1L << 21;
    public static final long MASK_ENTITY_MOUNT = 1L << 22;
    public static final long MASK_ENTITY_DISMOUNT = 1L << 23;
    public static final long MASK_PLAYER_SWAP_HAND_ITEMS = 1L << 24;

    private static final List<JavaPlugin> PAPER_PLUGINS = new ArrayList<>();
    private static final List<Lifecycle> RINE_PLUGINS = new ArrayList<>();
    private static final List<URLClassLoader> RINE_LOADERS = new ArrayList<>();
    private static final Set<String> REGISTERED_COMMANDS = Collections.synchronizedSet(new LinkedHashSet<>());
    private static volatile boolean hasInitializedOnce = false;

    static {
        RineLifecycleEventManager.addCommandRegisteredHook(REGISTERED_COMMANDS::add);
    }

    private Host() {}

    public static void init(String[] jarPaths) {
        RineServer srv = RineServer.initIfNeeded();
        // Pre-warm Paper Adventure/Chat, sync event, and Netty packet classes off-tick
        ChatRenderer.defaultRenderer();
        SignedMessage.system("", Component.empty());
        PlainTextComponentSerializer.plainText().serialize(Component.empty());
        AsyncChatEvent.getHandlerList();
        AsyncPlayerChatEvent.getHandlerList();
        BlockBreakEvent.getHandlerList();
        BlockPlaceEvent.getHandlerList();
        PlayerMoveEvent.getHandlerList();
        try {
            Class.forName("rine.paper.nms.RineNettyChannel");
            Class.forName("rine.paper.nms.PacketEventsAdapter");
            Class.forName("net.minecraft.network.protocol.game.PacketCodec");
            Class.forName("net.minecraft.network.protocol.game.CorePlayPackets");
            io.netty.buffer.Unpooled.wrappedBuffer(new byte[0]).release();
        } catch (Throwable ignored) {}

        for (RinePluginLoader.Candidate cand : RinePluginLoader.discoverAndSort(jarPaths)) {
            try {
                loadCandidate(cand);
            } catch (Throwable t) {
                Log.error("failed to load " + cand.jarPath(), t);
            }
        }

        srv.pluginManagerImpl().callEvent(
            new ServerLoadEvent(hasInitializedOnce ? ServerLoadEvent.LoadType.RELOAD : ServerLoadEvent.LoadType.STARTUP)
        );
        hasInitializedOnce = true;
    }

    private static void loadCandidate(RinePluginLoader.Candidate cand) throws Exception {
        File jarFile = cand.jarPath().toFile();
        if (cand.kind() == RinePluginLoader.Kind.RINE) {
            loadRinePlugin(jarFile, cand.desc());
            return;
        }
        loadPaperPlugin(jarFile, cand.desc(), cand.bootstrapper(), cand.loaderClass(), cand.libraries());
    }

    private static void loadPaperPlugin(
        File jarFile,
        PluginDescriptionFile desc,
        String bootstrapper,
        String loaderClass,
        List<String> libraries
    ) throws Exception {
        RineServer srv = RineServer.get();
        File pluginsDir = jarFile.getParentFile();
        File rawDataFolder = new File(pluginsDir, desc.getName());
        File relDataFolder = rawDataFolder;
        try {
            Path cwd = Path.of(System.getProperty("user.dir", ".")).toAbsolutePath().normalize();
            Path absData = rawDataFolder.toPath().toAbsolutePath().normalize();
            if (absData.startsWith(cwd) && !absData.equals(cwd)) {
                relDataFolder = cwd.relativize(absData).toFile();
            }
        } catch (Throwable ignored) {}
        final File dataFolder = relDataFolder;
        List<URL> libUrls = new ArrayList<>(RineLibraryResolver.resolve(libraries, pluginsDir));

        if (loaderClass != null && !loaderClass.isBlank()) {
            try (URLClassLoader tmpLoader = new URLClassLoader(new URL[]{jarFile.toURI().toURL()}, Host.class.getClassLoader())) {
                Class<?> lc = Class.forName(loaderClass, true, tmpLoader);
                Object loaderObj = lc.getDeclaredConstructor().newInstance();
                if (loaderObj instanceof PluginLoader pl) {
                    RinePluginClasspathBuilder builder = new RinePluginClasspathBuilder(desc, dataFolder, jarFile);
                    pl.classloader(builder);
                    libUrls.addAll(builder.resolvedUrls());
                }
            } catch (Throwable t) {
                Log.error("paper-plugin loader failed for " + desc.getName(), t);
            }
        }

        RinePluginClassLoader loader = new RinePluginClassLoader(
            Host.class.getClassLoader(), desc, dataFolder, jarFile, srv, libUrls
        );

        PluginBootstrap pbInstance = null;
        PluginProviderContext pbContext = null;
        if (bootstrapper != null && !bootstrapper.isBlank()) {
            try {
                Class<?> bsClass = Class.forName(bootstrapper, true, loader);
                Object bsObj = bsClass.getDeclaredConstructor().newInstance();
                if (bsObj instanceof PluginBootstrap pb) {
                    final RineLifecycleEventManager<BootstrapContext>[] mgrRef = new RineLifecycleEventManager[1];
                    BootstrapContext ctx = Proxies.implement(BootstrapContext.class, new Object() {
                        public io.papermc.paper.plugin.configuration.PluginMeta getPluginMeta() { return desc; }
                        public io.papermc.paper.plugin.configuration.PluginMeta getConfiguration() { return desc; }
                        public Path getDataDirectory() { return dataFolder.toPath(); }
                        public ComponentLogger getLogger() { return ComponentLogger.logger(desc.getName()); }
                        public Path getPluginSource() { return jarFile.toPath(); }
                        public LifecycleEventManager<BootstrapContext> getLifecycleManager() { return mgrRef[0]; }
                    });
                    mgrRef[0] = new RineLifecycleEventManager<>(ctx, desc.getName());
                    pb.bootstrap(ctx);
                    mgrRef[0].fireCommands(ReloadableRegistrarEvent.Cause.INITIAL);
                    pbInstance = pb;
                    pbContext = ctx;
                }
            } catch (Throwable t) {
                Log.error("paper-plugin bootstrapper failed for " + desc.getName(), t);
            }
        }

        Object instance = null;
        if (pbInstance != null && pbContext != null) {
            try {
                instance = pbInstance.createPlugin(pbContext);
            } catch (Throwable t) {
                Log.error("paper-plugin bootstrapper createPlugin failed for " + desc.getName() + "; falling back to default constructor", t);
            }
        }
        if (instance == null) {
            Class<?> mainClass = Class.forName(desc.getMain(), true, loader);
            instance = mainClass.getDeclaredConstructor().newInstance();
        }
        if (instance instanceof JavaPlugin jp) {
            srv.pluginManagerImpl().addPlugin(jp);
            List<Permission> pluginPerms = desc.getPermissions();
            if (pluginPerms != null && !pluginPerms.isEmpty()) {
                for (Permission perm : pluginPerms) {
                    if (perm == null) continue;
                    try {
                        srv.pluginManagerImpl().addPermission(perm, false);
                    } catch (IllegalArgumentException ignored) {
                    }
                }
                srv.pluginManagerImpl().dirtyPermissibles();
            }
            registerPluginCommands(srv, jp, desc);
            PAPER_PLUGINS.add(jp);
            try {
                jp.onLoad();
                RineLifecycleEventManager<Plugin> mgr = RineInternalAPIBridge.getLifecycleManager(jp);
                if (mgr != null) mgr.fireCommands(ReloadableRegistrarEvent.Cause.INITIAL);
                Method setEnabled = JavaPlugin.class.getDeclaredMethod("setEnabled", boolean.class);
                setEnabled.setAccessible(true);
                setEnabled.invoke(jp, true);
                if (!jp.isEnabled()) {
                    PAPER_PLUGINS.remove(jp);
                    try {
                        srv.getServicesManager().unregisterAll(jp);
                    } catch (Throwable ignored) {}
                    try {
                        srv.schedulerImpl().cancelTasks(jp);
                    } catch (Throwable ignored) {}
                    RineInternalAPIBridge.removeLifecycleManager(jp);
                    Log.warn("Paper plugin " + desc.getName() + " disabled itself during onEnable");
                } else {
                    if (mgr != null) mgr.fireCommands(ReloadableRegistrarEvent.Cause.INITIAL);
                    srv.pluginManagerImpl().callEvent(new PluginEnableEvent(jp));
                    Log.info("enabled Paper plugin " + desc.getName() + " v" + desc.getVersion());
                }
            } catch (Throwable t) {
                Log.error("onEnable failed for " + desc.getName(), t);
                PAPER_PLUGINS.remove(jp);
                try {
                    Method setEnabled = JavaPlugin.class.getDeclaredMethod("setEnabled", boolean.class);
                    setEnabled.setAccessible(true);
                    setEnabled.invoke(jp, false);
                } catch (Throwable ignored) {}
                try {
                    srv.pluginManagerImpl().disablePlugin(jp);
                } catch (Throwable ignored) {}
                try {
                    srv.getServicesManager().unregisterAll(jp);
                } catch (Throwable ignored) {}
                try {
                    srv.schedulerImpl().cancelTasks(jp);
                } catch (Throwable ignored) {}
                RineInternalAPIBridge.removeLifecycleManager(jp);
            }
        } else if (instance instanceof Lifecycle lc) {
            lc.bind(desc.getName(), rine.api.Server.get());
            RINE_PLUGINS.add(lc);
            lc.enable();
            Log.info("enabled Rine plugin " + desc.getName());
        } else {
            throw new IllegalStateException(desc.getMain() + " must extend JavaPlugin or RinePlugin");
        }
    }

    private static void loadRinePlugin(File jarFile, PluginDescriptionFile desc) throws Exception {
        URLClassLoader loader = new URLClassLoader(new URL[]{jarFile.toURI().toURL()}, Host.class.getClassLoader());
        RINE_LOADERS.add(loader);
        Class<?> mainClass = Class.forName(desc.getMain(), true, loader);
        Object instance = mainClass.getDeclaredConstructor().newInstance();
        if (!(instance instanceof Lifecycle lc)) {
            throw new IllegalStateException(desc.getMain() + " must extend RinePlugin");
        }
        lc.bind(desc.getName(), rine.api.Server.get());
        RINE_PLUGINS.add(lc);
        lc.enable();
        Log.info("enabled Rine plugin " + desc.getName());
    }

    @SuppressWarnings("unchecked")
    private static void registerPluginCommands(RineServer srv, JavaPlugin plugin, PluginDescriptionFile desc) {
        Map<String, Map<String, Object>> cmds = desc.getCommands();
        if (cmds == null || cmds.isEmpty()) return;
        try {
            Constructor<PluginCommand> ctor = PluginCommand.class.getDeclaredConstructor(String.class, Plugin.class);
            ctor.setAccessible(true);
            for (Map.Entry<String, Map<String, Object>> e : cmds.entrySet()) {
                String cmdName = e.getKey();
                if (cmdName == null || cmdName.isBlank()) continue;
                PluginCommand pc = ctor.newInstance(cmdName, plugin);
                Map<String, Object> attrs = e.getValue();
                if (attrs != null) {
                    if (attrs.get("description") instanceof String d) pc.setDescription(d);
                    if (attrs.get("usage") instanceof String u) pc.setUsage(u);
                    if (attrs.get("permission") instanceof String perm) pc.setPermission(perm);
                    if (attrs.get("permission-message") instanceof String pm) pc.setPermissionMessage(pm);
                    Object aliasesObj = attrs.get("aliases");
                    List<String> aliases = new ArrayList<>();
                    if (aliasesObj instanceof String s && !s.isBlank()) {
                        aliases.add(s.trim());
                    } else if (aliasesObj instanceof Iterable<?> it) {
                        for (Object o : it) {
                            if (o != null && !o.toString().isBlank()) aliases.add(o.toString().trim());
                        }
                    }
                    if (!aliases.isEmpty()) {
                        pc.setAliases(aliases);
                        for (String al : aliases) REGISTERED_COMMANDS.add(al.toLowerCase());
                    }
                }
                srv.commandMapImpl().register(desc.getName().toLowerCase(), pc);
                REGISTERED_COMMANDS.add(cmdName.toLowerCase());
            }
        } catch (Throwable t) {
            Log.error("failed to register commands for " + desc.getName(), t);
        }
    }

    public static void dispatch(String[] packed) {
        for (String s : packed) {
            deliver(s);
        }
    }

    public static boolean syncCancel(String packed) {
        return deliver(packed);
    }

    public static byte[] interceptPacket(String playerName, boolean outbound, byte[] raw) {
        try {
            RinePlayer rp = RineServer.get().getOnlinePlayerImpl(playerName);
            if (rp == null || rp.nmsHandle() == null || rp.nmsHandle().connection == null) {
                return new byte[0];
            }
            var conn = rp.nmsHandle().connection.connection;
            if (conn == null || conn.rineChannel() == null) {
                return new byte[0];
            }
            return outbound ? conn.rineChannel().fireRustOutbound(raw) : conn.rineChannel().fireRustInbound(raw);
        } catch (Throwable t) {
            Log.error("interceptPacket failed for " + playerName, t);
            return new byte[0];
        }
    }

    public static String[] drainActions() {
        RineServer.get().schedulerImpl().pollHeadlessSyncFallback();
        rine.paper.nms.RineNettyChannel.recomputeGlobalInterceptMask();
        List<String> out = new ArrayList<>();
        Collections.addAll(out, rine.api.Server.get().drainActions());
        out.addAll(NativeBridge.drainFallbackActions());
        return out.toArray(new String[0]);
    }

    public static String[] commands() {
        Set<String> names = new LinkedHashSet<>(rine.api.Server.get().commandNames());
        names.addAll(REGISTERED_COMMANDS);
        try {
            names.addAll(RineServer.get().commandMapImpl().getKnownCommands().keySet());
        } catch (Throwable ignored) {}
        return names.toArray(new String[0]);
    }

    public static String[] tabComplete(String senderName, String fullLine) {
        try {
            RineServer srv = RineServer.get();
            CommandSender sender = isConsoleSenderName(senderName)
                ? srv.getConsoleSender()
                : srv.getOrCreatePlayer(senderName).asBukkit();
            String clean = fullLine == null ? "" : (fullLine.startsWith("/") ? fullLine.substring(1) : fullLine);
            List<String> matches = srv.commandMapImpl().tabComplete(sender, clean);
            return matches == null ? new String[0] : matches.toArray(new String[0]);
        } catch (Throwable t) {
            Log.error("tabComplete failed for " + senderName, t);
            return new String[0];
        }
    }

    public static String[] commandSpecsJson() {
        try {
            RineServer srv = RineServer.get();
            Map<String, Command> known = srv.commandMapImpl().getKnownCommands();
            Map<Command, Set<String>> knownKeys = new IdentityHashMap<>();
            for (Map.Entry<String, Command> e : known.entrySet()) {
                Command cmd = e.getValue();
                String k = e.getKey();
                if (cmd != null && k != null && !k.equalsIgnoreCase(cmd.getName())) {
                    knownKeys.computeIfAbsent(cmd, ignored -> new LinkedHashSet<>()).add(k);
                }
            }
            Map<Command, Boolean> seen = new IdentityHashMap<>();
            List<String> specs = new ArrayList<>();
            for (Command cmd : known.values()) {
                if (cmd == null || seen.put(cmd, Boolean.TRUE) != null) continue;
                Set<String> aliases = new LinkedHashSet<>();
                if (cmd.getAliases() != null) aliases.addAll(cmd.getAliases());
                Set<String> extra = knownKeys.get(cmd);
                if (extra != null) aliases.addAll(extra);
                aliases.removeIf(a -> a == null || a.equalsIgnoreCase(cmd.getName()));
                Map<String, Object> spec = new LinkedHashMap<>();
                spec.put("name", cmd.getName());
                spec.put("aliases", new ArrayList<>(aliases));
                spec.put("subcommands", List.of());
                spec.put("permission", cmd.getPermission());
                spec.put("min_op_level", 0);
                spec.put("description", cmd.getDescription() != null ? cmd.getDescription() : "");
                spec.put("usage", cmd.getUsage() != null ? cmd.getUsage() : "/" + cmd.getName());
                specs.add(RineJson.GSON.toJson(spec));
            }
            return specs.toArray(new String[0]);
        } catch (Throwable t) {
            Log.error("commandSpecsJson failed", t);
            return new String[0];
        }
    }

    public static long syncMask() {
        EventBus bus = EventBus.get();
        long mask = 0L;
        if (bus.has(ChatEvent.class) || hasPaperListeners(AsyncPlayerChatEvent.getHandlerList()) || hasPaperListeners(AsyncChatEvent.getHandlerList())) {
            mask |= MASK_CHAT;
        }
        if (bus.has(rine.api.BlockBreakEvent.class) || hasPaperListeners(BlockBreakEvent.getHandlerList())) {
            mask |= MASK_BLOCK_BREAK;
        }
        if (bus.has(rine.api.BlockPlaceEvent.class) || hasPaperListeners(BlockPlaceEvent.getHandlerList())) {
            mask |= MASK_BLOCK_PLACE;
        }
        if (bus.has(CommandEvent.class) || hasPaperListeners(PlayerCommandPreprocessEvent.getHandlerList()) || hasPaperListeners(ServerCommandEvent.getHandlerList())) {
            mask |= MASK_COMMAND;
        }
        if (hasPaperListeners(PlayerMoveEvent.getHandlerList())) {
            mask |= MASK_MOVE;
        }
        if (hasPaperListeners(PlayerInteractEvent.getHandlerList())) {
            mask |= MASK_INTERACT;
        }
        if (hasPaperListeners(EntityDamageEvent.getHandlerList()) || hasPaperListeners(EntityDamageByEntityEvent.getHandlerList())) {
            mask |= MASK_ENTITY_DAMAGE;
        }
        if (hasPaperListeners(InventoryClickEvent.getHandlerList()) || hasPaperListeners(InventoryDragEvent.getHandlerList())) {
            mask |= MASK_INVENTORY_CLICK;
        }
        if (hasPaperListeners(EntitySpawnEvent.getHandlerList())) {
            mask |= MASK_ENTITY_SPAWN;
        }
        if (hasPaperListeners(BlockExplodeEvent.getHandlerList()) || hasPaperListeners(EntityExplodeEvent.getHandlerList())) {
            mask |= MASK_EXPLOSION;
        }
        if (hasPaperListeners(WeatherChangeEvent.getHandlerList()) || hasPaperListeners(ThunderChangeEvent.getHandlerList())) {
            mask |= MASK_WEATHER_CHANGE;
        }
        if (hasPaperListeners(PlayerCustomClickEvent.getHandlerList())) {
            mask |= MASK_CUSTOM_CLICK_ACTION;
        }
        if (hasPaperListeners(PlayerTeleportEvent.getHandlerList())) {
            mask |= MASK_PLAYER_TELEPORT;
        }
        if (hasPaperListeners(PlayerDropItemEvent.getHandlerList())) {
            mask |= MASK_PLAYER_DROP_ITEM;
        }
        if (hasPaperListeners(PlayerGameModeChangeEvent.getHandlerList())) {
            mask |= MASK_PLAYER_GAME_MODE_CHANGE;
        }
        if (hasPaperListeners(InventoryOpenEvent.getHandlerList())) {
            mask |= MASK_INVENTORY_OPEN;
        }
        if (hasPaperListeners(SignChangeEvent.getHandlerList())) {
            mask |= MASK_SIGN_CHANGE;
        }
        if (hasPaperListeners(ProjectileLaunchEvent.getHandlerList())) {
            mask |= MASK_PROJECTILE_LAUNCH;
        }
        if (hasPaperListeners(AsyncPlayerPreLoginEvent.getHandlerList())) {
            mask |= MASK_PLAYER_PRE_LOGIN;
        }
        if (hasPaperListeners(PlayerLoginEvent.getHandlerList())) {
            mask |= MASK_PLAYER_LOGIN;
        }
        if (hasPaperListeners(PlayerInteractEntityEvent.getHandlerList())) {
            mask |= MASK_INTERACT_ENTITY;
        }
        if (hasPaperListeners(PlayerToggleSneakEvent.getHandlerList())) {
            mask |= MASK_PLAYER_TOGGLE_SNEAK;
        }
        if (hasPaperListeners(EntityMountEvent.getHandlerList())) {
            mask |= MASK_ENTITY_MOUNT;
        }
        if (hasPaperListeners(EntityDismountEvent.getHandlerList())) {
            mask |= MASK_ENTITY_DISMOUNT;
        }
        if (hasPaperListeners(PlayerSwapHandItemsEvent.getHandlerList())) {
            mask |= MASK_PLAYER_SWAP_HAND_ITEMS;
        }
        return mask;
    }

    private static boolean hasPaperListeners(HandlerList hl) {
        return hl != null && hl.getRegisteredListeners().length > 0;
    }

    public static void shutdown() {
        RineServer srv = RineServer.get();
        for (int i = PAPER_PLUGINS.size() - 1; i >= 0; i--) {
            JavaPlugin jp = PAPER_PLUGINS.get(i);
            try {
                srv.pluginManagerImpl().callEvent(new PluginDisableEvent(jp));
            } catch (Throwable ignored) {}
            try {
                Method setEnabled = JavaPlugin.class.getDeclaredMethod("setEnabled", boolean.class);
                setEnabled.setAccessible(true);
                setEnabled.invoke(jp, false);
            } catch (Throwable t) {
                try { jp.onDisable(); } catch (Throwable t2) { Log.error("onDisable failed for " + jp.getName(), t2); }
            }
            try {
                srv.getServicesManager().unregisterAll(jp);
            } catch (Throwable ignored) {}
            RineInternalAPIBridge.removeLifecycleManager(jp);
        }
        PAPER_PLUGINS.clear();
        srv.messengerImpl().clear();
        for (int i = RINE_PLUGINS.size() - 1; i >= 0; i--) {
            try { RINE_PLUGINS.get(i).disable(); } catch (Throwable t) { Log.error("onDisable failed", t); }
        }
        RINE_PLUGINS.clear();
        REGISTERED_COMMANDS.clear();
        srv.commandMapImpl().clearCommands();
        HandlerList.unregisterAll();
        srv.pluginManagerImpl().clear();
        srv.schedulerImpl().shutdown();
        srv.paperSchedulersImpl().shutdown();
        RineNettyChannel.clearPluginHandlersAll();
        srv.clearPluginState();
        rine.paper.spi.RineLog4jProvider.clearFiltersAll();
        RineClassLoaderStorage.closeAllLoaders();
        for (URLClassLoader cl : RINE_LOADERS) {
            try { cl.close(); } catch (Throwable ignored) {}
        }
        RINE_LOADERS.clear();
    }

    private static boolean deliver(String packed) {
        try {
            if (packed != null && packed.startsWith("{")) {
                return routeJson(RineJson.parseObject(packed));
            }
            return routeLegacy(Wire.split(packed));
        } catch (Throwable t) {
            Log.error("cannot handle event " + packed, t);
            return false;
        }
    }

    private static ItemStack safeItemStack(Material m) {
        return safeItemStack(m, 1);
    }

    private static ItemStack safeItemStack(Material m, int count) {
        if (m == null || m == Material.AIR || count <= 0) return ItemStack.empty();
        try {
            return m.isItem() ? new ItemStack(m, count) : ItemStack.empty();
        } catch (Throwable t) {
            return ItemStack.empty();
        }
    }

    private static boolean callPaper(Event ev) {
        RineServer.get().pluginManagerImpl().callEvent(ev);
        return ev instanceof Cancellable c && c.isCancelled();
    }

    private static boolean isConsoleSenderName(String name) {
        return name == null || name.isBlank()
            || "CONSOLE".equalsIgnoreCase(name)
            || "Rcon".equalsIgnoreCase(name)
            || "@".equals(name);
    }

    private static boolean dispatchCommand(RineServer srv, CommandSender sender, String rawLine) {
        String line = rawLine == null ? "" : rawLine;
        if (sender instanceof Player pl) {
            String withSlash = line.startsWith("/") ? line : "/" + line;
            if (hasPaperListeners(PlayerCommandPreprocessEvent.getHandlerList())) {
                PlayerCommandPreprocessEvent ev = new PlayerCommandPreprocessEvent(pl, withSlash);
                if (callPaper(ev)) return true;
                line = ev.getMessage();
            }
            String bare = line.startsWith("/") ? line.substring(1) : line;
            if (!bare.isBlank()) {
                srv.commandMapImpl().dispatch(pl, bare.trim());
            }
            if (EventBus.get().has(CommandEvent.class)) {
                return EventBus.get().dispatch(new CommandEvent(pl.getName(), line));
            }
            return false;
        } else {
            String bare = line.startsWith("/") ? line.substring(1) : line;
            if (hasPaperListeners(ServerCommandEvent.getHandlerList())) {
                ServerCommandEvent ev = new ServerCommandEvent(sender, bare);
                if (callPaper(ev)) return true;
                bare = ev.getCommand();
            }
            if (bare != null && !bare.isBlank()) {
                srv.commandMapImpl().dispatch(sender, bare.trim());
            }
            return false;
        }
    }

    private static RineWorld worldFromEvent(RineServer srv, JsonObject obj, RinePlayer fallbackPlayer) {
        if (obj.has("dim") && !obj.get("dim").isJsonNull()) {
            return srv.worldForDim(obj.get("dim").getAsString());
        }
        if (fallbackPlayer != null) {
            return srv.worldForDim(fallbackPlayer.getWorld().getName());
        }
        return srv.worldForDim("minecraft:overworld");
    }

    private static boolean routeJson(JsonObject obj) {
        String kind = obj.has("event") ? obj.get("event").getAsString() : "";
        RineServer srv = RineServer.get();
        return switch (kind) {
            case "server_tick" -> {
                long tick = obj.has("tick") ? obj.get("tick").getAsLong() : 0L;
                srv.nmsServer().setTickCount((int) tick);
                try {
                    srv.nmsServer().tickEntities();
                } catch (Throwable t) {
                    Log.error("nmsServer.tickEntities failed", t);
                }
                srv.schedulerImpl().tick(tick);
                yield false;
            }
            case "command_from" -> {
                String line = obj.has("line") ? obj.get("line").getAsString() : "";
                CommandSender sender = srv.getConsoleSender();
                if (obj.has("sender") && obj.get("sender").isJsonObject()) {
                    JsonObject sObj = obj.getAsJsonObject("sender");
                    String sk = sObj.has("kind") ? sObj.get("kind").getAsString() : "console";
                    if ("player".equalsIgnoreCase(sk) && sObj.has("name")) {
                        String pname = sObj.get("name").getAsString();
                        if (!isConsoleSenderName(pname)) {
                            sender = srv.getOrCreatePlayer(pname).asBukkit();
                        }
                    }
                }
                yield dispatchCommand(srv, sender, line);
            }
            case "command" -> {
                String name = obj.has("name") ? obj.get("name").getAsString() : "CONSOLE";
                String line = obj.has("line") ? obj.get("line").getAsString() : "";
                CommandSender sender = isConsoleSenderName(name)
                    ? srv.getConsoleSender()
                    : srv.getOrCreatePlayer(name).asBukkit();
                yield dispatchCommand(srv, sender, line);
            }
            case "move" -> {
                String name = obj.get("name").getAsString();
                String dim = obj.has("dim") ? obj.get("dim").getAsString() : "minecraft:overworld";
                RineWorld w = srv.worldForDim(dim);
                RinePlayer rp = srv.getOrCreatePlayer(name);
                Location from = rp.getLocation();
                if (obj.has("from") && obj.get("from").isJsonArray()) {
                    JsonArray fromArr = obj.getAsJsonArray("from");
                    if (fromArr.size() >= 3) {
                        from = new Location(
                            w.asBukkit(),
                            fromArr.get(0).getAsDouble(),
                            fromArr.get(1).getAsDouble(),
                            fromArr.get(2).getAsDouble(),
                            from.getYaw(),
                            from.getPitch()
                        );
                    }
                }
                JsonArray toArr = obj.getAsJsonArray("to");
                double tx = toArr.get(0).getAsDouble(), ty = toArr.get(1).getAsDouble(), tz = toArr.get(2).getAsDouble();
                float yaw = obj.get("yaw").getAsFloat(), pitch = obj.get("pitch").getAsFloat();
                Location to = new Location(w.asBukkit(), tx, ty, tz, yaw, pitch);
                if (hasPaperListeners(PlayerMoveEvent.getHandlerList())) {
                    PlayerMoveEvent moveEv = new PlayerMoveEvent(rp.asBukkit(), from, to);
                    boolean cancelled = callPaper(moveEv);
                    if (!cancelled) {
                        Location finalTo = moveEv.getTo();
                        RineWorld finalW = (finalTo.getWorld() != null)
                            ? srv.worldForDim(finalTo.getWorld().getName()) : w;
                        rp.updatePos(finalW, finalTo.getX(), finalTo.getY(), finalTo.getZ(), finalTo.getYaw(), finalTo.getPitch());
                    }
                    yield cancelled;
                }
                rp.updatePos(w, tx, ty, tz, yaw, pitch);
                yield false;
            }
            case "block_break" -> {
                String name = obj.get("name").getAsString();
                int x = obj.get("x").getAsInt(), y = obj.get("y").getAsInt(), z = obj.get("z").getAsInt();
                String block = obj.has("block") ? obj.get("block").getAsString() : "minecraft:air";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                RineWorld w = worldFromEvent(srv, obj, rp);
                boolean c = false;
                if (EventBus.get().has(rine.api.BlockBreakEvent.class)) {
                    c |= EventBus.get().dispatch(new rine.api.BlockBreakEvent(name, x, y, z, block));
                }
                if (hasPaperListeners(BlockBreakEvent.getHandlerList())) {
                    Block b = w.createBlock(x, y, z, block);
                    c |= callPaper(new BlockBreakEvent(b, rp.asBukkit()));
                }
                yield c;
            }
            case "block_place" -> {
                String name = obj.get("name").getAsString();
                int x = obj.get("x").getAsInt(), y = obj.get("y").getAsInt(), z = obj.get("z").getAsInt();
                String block = obj.has("block") ? obj.get("block").getAsString() : "minecraft:air";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                RineWorld w = worldFromEvent(srv, obj, rp);
                boolean c = false;
                if (EventBus.get().has(rine.api.BlockPlaceEvent.class)) {
                    c |= EventBus.get().dispatch(new rine.api.BlockPlaceEvent(name, x, y, z, block));
                }
                if (hasPaperListeners(BlockPlaceEvent.getHandlerList())) {
                    Block b = w.createBlock(x, y, z, block);
                    c |= callPaper(new BlockPlaceEvent(b, b.getState(), b, safeItemStack(RineWorld.materialFromState(block)), rp.asBukkit(), true, EquipmentSlot.HAND));
                }
                yield c;
            }
            case "entity_damage" -> {
                boolean hasBase = hasPaperListeners(EntityDamageEvent.getHandlerList());
                boolean hasByEntity = hasPaperListeners(EntityDamageByEntityEvent.getHandlerList());
                if (!hasBase && !hasByEntity) yield false;
                int eid = obj.has("entity_id") ? obj.get("entity_id").getAsInt() : 0;
                String et = obj.has("entity_type") ? obj.get("entity_type").getAsString() : "minecraft:pig";
                String causeStr = obj.has("cause") ? obj.get("cause").getAsString() : "custom";
                double amount = obj.has("amount") ? obj.get("amount").getAsDouble() : 0.0;
                String attacker = obj.has("attacker") && !obj.get("attacker").isJsonNull() ? obj.get("attacker").getAsString() : null;
                RinePlayer damager = (attacker != null && !attacker.isEmpty()) ? srv.getOrCreatePlayer(attacker) : null;
                RinePlayer victimPlayer = srv.findOnlinePlayerByEid(eid);
                if (victimPlayer == null && ("minecraft:player".equalsIgnoreCase(et) || "player".equalsIgnoreCase(et))) {
                    if (srv.onlinePlayerCount() == 1) {
                        victimPlayer = srv.firstOnlinePlayer();
                    }
                }
                RineWorld w = worldFromEvent(srv, obj, damager != null ? damager : victimPlayer);
                double ex = obj.has("x") ? obj.get("x").getAsDouble() : (damager != null ? damager.getLocation().getX() : 0.0);
                double ey = obj.has("y") ? obj.get("y").getAsDouble() : (damager != null ? damager.getLocation().getY() : 64.0);
                double ez = obj.has("z") ? obj.get("z").getAsDouble() : (damager != null ? damager.getLocation().getZ() : 0.0);
                Entity ent = victimPlayer != null ? victimPlayer.asBukkit() : RineEntity.create(w, eid, et, ex, ey, ez);
                EntityDamageEvent.DamageCause cause = parseDamageCause(causeStr);
                if (damager != null) {
                    yield callPaper(new EntityDamageByEntityEvent(damager.asBukkit(), ent, cause, DamageSource.builder(DamageType.GENERIC).build(), amount));
                }
                yield callPaper(new EntityDamageEvent(ent, cause, DamageSource.builder(DamageType.GENERIC).build(), amount));
            }
            case "entity_death" -> {
                if (!hasPaperListeners(EntityDeathEvent.getHandlerList())) yield false;
                int eid = obj.has("entity_id") ? obj.get("entity_id").getAsInt() : 0;
                String et = obj.has("entity_type") ? obj.get("entity_type").getAsString() : "minecraft:pig";
                RineWorld w = worldFromEvent(srv, obj, null);
                double ex = obj.has("x") ? obj.get("x").getAsDouble() : 0.0;
                double ey = obj.has("y") ? obj.get("y").getAsDouble() : 64.0;
                double ez = obj.has("z") ? obj.get("z").getAsDouble() : 0.0;
                LivingEntity ent = RineEntity.createLiving(w, eid, et, ex, ey, ez);
                yield callPaper(new EntityDeathEvent(ent, DamageSource.builder(DamageType.GENERIC).build(), new ArrayList<>(), 0));
            }
            case "player_death" -> {
                if (!hasPaperListeners(PlayerDeathEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                String msg = obj.has("message") ? obj.get("message").getAsString() : "";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                yield callPaper(new PlayerDeathEvent(
                    rp.asBukkit(), DamageSource.builder(DamageType.GENERIC).build(), new ArrayList<>(), 0, Component.text(msg), false
                ));
            }
            case "inventory_click" -> {
                if (!hasPaperListeners(InventoryClickEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                int windowId = obj.has("window_id") ? obj.get("window_id").getAsInt() : 0;
                boolean isVirtual = obj.has("is_virtual") && obj.get("is_virtual").getAsBoolean();
                int slot = obj.has("slot") ? obj.get("slot").getAsInt() : 0;
                int button = obj.has("button") ? obj.get("button").getAsInt() : 0;
                int mode = obj.has("mode") ? obj.get("mode").getAsInt() : 0;
                String item = obj.has("item") ? obj.get("item").getAsString() : "minecraft:air";
                int count = obj.has("count") ? Math.max(1, obj.get("count").getAsInt()) : 1;
                RinePlayer rp = srv.getOrCreatePlayer(name);
                InventoryView iv;
                if (isVirtual && rp.activeInventoryView() != null) {
                    iv = rp.activeInventoryView().asBukkit();
                } else if (!isVirtual && windowId > 0) {
                    if (rp.activeInventoryView() != null) {
                        iv = rp.activeInventoryView().asBukkit();
                    } else {
                        int topSize = slot >= 63 ? 54 : Math.max(27, ((Math.max(0, slot - 35) + 8) / 9) * 9);
                        iv = new RineInventoryView(
                            srv.createInventory(rp.asBukkit(), topSize, ""),
                            rp.getInventory(), rp.asBukkit(), InventoryType.CHEST, Component.empty()
                        ).asBukkit();
                    }
                } else if (windowId > 0) {
                    int topSize = slot >= 63 ? 54 : Math.max(27, ((Math.max(0, slot - 35) + 8) / 9) * 9);
                    iv = new RineInventoryView(
                        srv.createInventory(rp.asBukkit(), topSize, ""),
                        rp.getInventory(), rp.asBukkit(), InventoryType.CHEST, Component.empty()
                    ).asBukkit();
                } else {
                    iv = rp.defaultViewBukkit();
                }
                InventoryType.SlotType slotType = iv.getSlotType(slot);
                ClickType ct = resolveClickType(mode, button);
                InventoryAction act = resolveInventoryAction(ct);
                ItemStack clicked = iv.getItem(slot);
                if ((clicked == null || clicked.isEmpty()) && !"minecraft:air".equals(item)) {
                    if (iv.getInventory(slot) == rp.getInventory()) {
                        ItemStack local = safeItemStack(RineWorld.materialFromState(item), count);
                        if (!local.isEmpty()) {
                            rp.setLocalSlotQuiet(iv.convertSlot(slot), local);
                        }
                    }
                }
                InventoryClickEvent clickEv = (ct == ClickType.NUMBER_KEY)
                    ? new InventoryClickEvent(iv, slotType, slot, ct, act, button)
                    : new InventoryClickEvent(iv, slotType, slot, ct, act);
                yield callPaper(clickEv);
            }
            case "inventory_drag" -> {
                if (!hasPaperListeners(InventoryDragEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                RinePlayer rp = srv.getOrCreatePlayer(name);
                InventoryView iv = rp.getOpenInventory();
                Map<Integer, ItemStack> newItems = new LinkedHashMap<>();
                if (obj.has("slots") && obj.get("slots").isJsonArray()) {
                    for (JsonElement el : obj.getAsJsonArray("slots")) {
                        int rawSlot = el.getAsInt();
                        newItems.put(rawSlot, iv.getItem(rawSlot));
                    }
                }
                ItemStack oldCursor = rp.getItemOnCursor() != null ? rp.getItemOnCursor().clone() : ItemStack.empty();
                ItemStack newCursor = ItemStack.empty();
                boolean right = obj.has("button") && obj.get("button").getAsInt() == 1;
                yield callPaper(new InventoryDragEvent(iv, newCursor, oldCursor, right, newItems));
            }
            case "entity_spawn" -> {
                if (!hasPaperListeners(EntitySpawnEvent.getHandlerList())) yield false;
                int eid = obj.has("entity_id") ? obj.get("entity_id").getAsInt() : 0;
                String et = obj.has("entity_type") ? obj.get("entity_type").getAsString() : "minecraft:pig";
                RineWorld w = worldFromEvent(srv, obj, null);
                double x = obj.has("x") ? obj.get("x").getAsDouble() : 0.0;
                double y = obj.has("y") ? obj.get("y").getAsDouble() : 64.0;
                double z = obj.has("z") ? obj.get("z").getAsDouble() : 0.0;
                Entity ent = RineEntity.create(w, eid, et, x, y, z);
                yield callPaper(new EntitySpawnEvent(ent));
            }
            case "explosion" -> {
                boolean hasBlock = hasPaperListeners(BlockExplodeEvent.getHandlerList());
                boolean hasEntity = hasPaperListeners(EntityExplodeEvent.getHandlerList());
                if (!hasBlock && !hasEntity) yield false;
                RineWorld w = worldFromEvent(srv, obj, null);
                double dx = obj.has("x") ? obj.get("x").getAsDouble() : 0.0;
                double dy = obj.has("y") ? obj.get("y").getAsDouble() : 64.0;
                double dz = obj.has("z") ? obj.get("z").getAsDouble() : 0.0;
                boolean c = false;
                if (hasBlock) {
                    Block b = w.createBlock((int) Math.floor(dx), (int) Math.floor(dy), (int) Math.floor(dz), "minecraft:air");
                    c |= callPaper(new BlockExplodeEvent(b, b.getState(), new ArrayList<>(), 1.0f, ExplosionResult.DESTROY));
                }
                if (hasEntity) {
                    Entity src = RineEntity.create(w, 0, "minecraft:tnt", dx, dy, dz);
                    c |= callPaper(new EntityExplodeEvent(src, new Location(w.asBukkit(), dx, dy, dz), new ArrayList<>(), 1.0f, ExplosionResult.DESTROY));
                }
                yield c;
            }
            case "weather_change" -> {
                RineWorld w = worldFromEvent(srv, obj, null);
                boolean raining = obj.has("raining") && obj.get("raining").getAsBoolean();
                boolean thundering = obj.has("thundering") && obj.get("thundering").getAsBoolean();
                World bw = w.asBukkit();
                boolean c = false;
                if (hasPaperListeners(WeatherChangeEvent.getHandlerList())) {
                    c |= callPaper(new WeatherChangeEvent(bw, raining));
                }
                if (hasPaperListeners(ThunderChangeEvent.getHandlerList())) {
                    c |= callPaper(new ThunderChangeEvent(bw, thundering));
                }
                yield c;
            }
            case "chunk_load" -> {
                if (!hasPaperListeners(ChunkLoadEvent.getHandlerList())) yield false;
                RineWorld w = worldFromEvent(srv, obj, null);
                int cx = obj.has("cx") ? obj.get("cx").getAsInt() : 0;
                int cz = obj.has("cz") ? obj.get("cz").getAsInt() : 0;
                boolean isNew = obj.has("is_new") && obj.get("is_new").getAsBoolean();
                yield callPaper(new ChunkLoadEvent(w.getChunkAt(cx, cz), isNew));
            }
            case "chunk_unload" -> {
                RineWorld w = worldFromEvent(srv, obj, null);
                int cx = obj.has("cx") ? obj.get("cx").getAsInt() : 0;
                int cz = obj.has("cz") ? obj.get("cz").getAsInt() : 0;
                w.nmsLevel().evictChunk(cx, cz);
                if (!hasPaperListeners(ChunkUnloadEvent.getHandlerList())) yield false;
                yield callPaper(new ChunkUnloadEvent(w.getChunkAt(cx, cz)));
            }
            case "async_player_pre_login" -> {
                if (!hasPaperListeners(AsyncPlayerPreLoginEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                String uuidStr = obj.has("uuid") ? obj.get("uuid").getAsString() : "";
                String addrStr = obj.has("address") ? obj.get("address").getAsString() : "127.0.0.1";
                UUID uid = parseUuid(uuidStr, name);
                InetAddress addr = parseAddr(addrStr);
                AsyncPlayerPreLoginEvent ev = new AsyncPlayerPreLoginEvent(name, addr, uid);
                srv.pluginManagerImpl().callEvent(ev);
                yield ev.getLoginResult() != AsyncPlayerPreLoginEvent.Result.ALLOWED;
            }
            case "player_login" -> {
                if (!hasPaperListeners(PlayerLoginEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                String uuidStr = obj.has("uuid") ? obj.get("uuid").getAsString() : "";
                String host = obj.has("hostname") ? obj.get("hostname").getAsString() : "localhost";
                String addrStr = obj.has("address") ? obj.get("address").getAsString() : "127.0.0.1";
                InetAddress addr = parseAddr(addrStr);
                boolean wasOnline = srv.getOnlinePlayerImpl(name) != null;
                RinePlayer rp = srv.trackJoin(name, uuidStr, new InetSocketAddress(addr, 0));
                PlayerLoginEvent ev = new PlayerLoginEvent(rp.asBukkit(), host, addr);
                srv.pluginManagerImpl().callEvent(ev);
                if (ev.getResult() != PlayerLoginEvent.Result.ALLOWED) {
                    if (!wasOnline) {
                        srv.trackQuit(name);
                    }
                    yield true;
                }
                yield false;
            }
            case "interact" -> {
                if (!hasPaperListeners(PlayerInteractEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                String actStr = obj.has("action") ? obj.get("action").getAsString() : "right_click_block";
                int x = obj.has("x") ? obj.get("x").getAsInt() : 0;
                int y = obj.has("y") ? obj.get("y").getAsInt() : 64;
                int z = obj.has("z") ? obj.get("z").getAsInt() : 0;
                String item = obj.has("item") ? obj.get("item").getAsString() : "minecraft:air";
                String hand = obj.has("hand") ? obj.get("hand").getAsString() : "main_hand";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                RineWorld w = worldFromEvent(srv, obj, rp);
                Action action = switch (actStr.toLowerCase()) {
                    case "left_click_block" -> Action.LEFT_CLICK_BLOCK;
                    case "left_click_air" -> Action.LEFT_CLICK_AIR;
                    case "right_click_air" -> Action.RIGHT_CLICK_AIR;
                    case "physical" -> Action.PHYSICAL;
                    default -> Action.RIGHT_CLICK_BLOCK;
                };
                Block b = w.getBlockAt(x, y, z);
                EquipmentSlot slot = "off_hand".equalsIgnoreCase(hand) ? EquipmentSlot.OFF_HAND : EquipmentSlot.HAND;
                yield callPaper(new PlayerInteractEvent(rp.asBukkit(), action, safeItemStack(RineWorld.materialFromState(item)), b, BlockFace.UP, slot));
            }
            case "player_interact_entity" -> {
                if (!hasPaperListeners(PlayerInteractEntityEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                int eid = obj.has("entity_id") ? obj.get("entity_id").getAsInt() : 0;
                String et = obj.has("entity_type") ? obj.get("entity_type").getAsString() : "minecraft:villager";
                String hand = obj.has("hand") ? obj.get("hand").getAsString() : "main_hand";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                RineWorld w = worldFromEvent(srv, obj, rp);
                double ex = obj.has("x") ? obj.get("x").getAsDouble() : rp.getLocation().getX();
                double ey = obj.has("y") ? obj.get("y").getAsDouble() : rp.getLocation().getY();
                double ez = obj.has("z") ? obj.get("z").getAsDouble() : rp.getLocation().getZ();
                Entity ent = RineEntity.create(w, eid, et, ex, ey, ez);
                EquipmentSlot slot = "off_hand".equalsIgnoreCase(hand) ? EquipmentSlot.OFF_HAND : EquipmentSlot.HAND;
                yield callPaper(new PlayerInteractEntityEvent(rp.asBukkit(), ent, slot));
            }
            case "player_teleport" -> {
                if (!hasPaperListeners(PlayerTeleportEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                String toDim = obj.has("to_dim") ? obj.get("to_dim").getAsString() : "minecraft:overworld";
                double x = obj.has("x") ? obj.get("x").getAsDouble() : 0.0;
                double y = obj.has("y") ? obj.get("y").getAsDouble() : 64.0;
                double z = obj.has("z") ? obj.get("z").getAsDouble() : 0.0;
                RinePlayer rp = srv.getOrCreatePlayer(name);
                Location from = rp.getLocation();
                Location to = new Location(srv.worldForDim(toDim).asBukkit(), x, y, z);
                yield callPaper(new PlayerTeleportEvent(rp.asBukkit(), from, to, PlayerTeleportEvent.TeleportCause.PLUGIN));
            }
            case "player_respawn" -> {
                if (!hasPaperListeners(PlayerRespawnEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                RinePlayer rp = srv.getOrCreatePlayer(name);
                RineWorld w = worldFromEvent(srv, obj, rp);
                double x = obj.has("x") ? obj.get("x").getAsDouble() : 0.0;
                double y = obj.has("y") ? obj.get("y").getAsDouble() : 64.0;
                double z = obj.has("z") ? obj.get("z").getAsDouble() : 0.0;
                Location loc = new Location(w.asBukkit(), x, y, z);
                yield callPaper(new PlayerRespawnEvent(rp.asBukkit(), loc, false));
            }
            case "inventory_open" -> {
                if (!hasPaperListeners(InventoryOpenEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                int size = obj.has("size") ? obj.get("size").getAsInt() : 27;
                if (size <= 0) yield false;
                String title = obj.has("title") ? obj.get("title").getAsString() : "";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                Inventory inv = srv.createInventory(rp.asBukkit(), size, title);
                RineInventoryView view = new RineInventoryView(inv, rp.getInventory(), rp.asBukkit(), InventoryType.CHEST, Component.text(title));
                yield callPaper(new InventoryOpenEvent(view.asBukkit()));
            }
            case "inventory_close" -> {
                String name = obj.get("name").getAsString();
                String title = obj.has("title") ? obj.get("title").getAsString() : "";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                boolean shouldClear = System.currentTimeMillis() - rp.lastVirtualOpenMs() >= 50L;
                RineInventoryView cur = shouldClear ? rp.activeInventoryView() : null;
                if (shouldClear) {
                    rp.clearActiveInventoryView();
                }
                if (!hasPaperListeners(InventoryCloseEvent.getHandlerList())) yield false;
                InventoryView view = cur != null ? cur.asBukkit() : new RineInventoryView(
                    srv.createInventory(rp.asBukkit(), 27, title),
                    rp.getInventory(), rp.asBukkit(), InventoryType.CHEST, Component.text(title)
                ).asBukkit();
                yield callPaper(new InventoryCloseEvent(view));
            }
            case "plugin_message" -> {
                String player = obj.get("player").getAsString();
                String channel = obj.get("channel").getAsString();
                String b64 = obj.has("payload_b64") ? obj.get("payload_b64").getAsString() : "";
                byte[] data = java.util.Base64.getDecoder().decode(b64);
                RinePlayer rp = srv.getOrCreatePlayer(player);
                if ("minecraft:register".equalsIgnoreCase(channel) || "REGISTER".equalsIgnoreCase(channel)) {
                    String raw = new String(data, StandardCharsets.UTF_8);
                    for (String ch : raw.split("\0")) {
                        if (!ch.isBlank()) {
                            rp.addListeningChannel(ch);
                            srv.pluginManagerImpl().callEvent(new PlayerRegisterChannelEvent(rp.asBukkit(), ch));
                        }
                    }
                    yield false;
                }
                if ("minecraft:unregister".equalsIgnoreCase(channel) || "UNREGISTER".equalsIgnoreCase(channel)) {
                    String raw = new String(data, StandardCharsets.UTF_8);
                    for (String ch : raw.split("\0")) {
                        if (!ch.isBlank()) {
                            rp.removeListeningChannel(ch);
                            srv.pluginManagerImpl().callEvent(new PlayerUnregisterChannelEvent(rp.asBukkit(), ch));
                        }
                    }
                    yield false;
                }
                srv.messengerImpl().dispatchIncomingMessage(rp.asBukkit(), channel, data);
                yield false;
            }
            case "player_toggle_sneak" -> {
                String name = obj.get("name").getAsString();
                boolean sneaking = obj.has("sneaking") && obj.get("sneaking").getAsBoolean();
                RinePlayer rp = srv.getOrCreatePlayer(name);
                rp.setSneaking(sneaking);
                if (!hasPaperListeners(PlayerToggleSneakEvent.getHandlerList())) yield false;
                yield callPaper(new PlayerToggleSneakEvent(rp.asBukkit(), sneaking));
            }
            case "player_toggle_sprint" -> {
                String name = obj.get("name").getAsString();
                boolean sprinting = obj.has("sprinting") && obj.get("sprinting").getAsBoolean();
                RinePlayer rp = srv.getOrCreatePlayer(name);
                rp.setSprinting(sprinting);
                if (!hasPaperListeners(PlayerToggleSprintEvent.getHandlerList())) yield false;
                yield callPaper(new PlayerToggleSprintEvent(rp.asBukkit(), sprinting));
            }
            case "player_game_mode_change" -> {
                String name = obj.get("name").getAsString();
                String gmStr = obj.has("gamemode") ? obj.get("gamemode").getAsString() : "survival";
                GameMode gm = parseGameMode(gmStr);
                RinePlayer rp = srv.getOrCreatePlayer(name);
                if (!hasPaperListeners(PlayerGameModeChangeEvent.getHandlerList())) {
                    rp.setGameModeLocal(gm);
                    yield false;
                }
                boolean cancelled = callPaper(new PlayerGameModeChangeEvent(rp.asBukkit(), gm));
                if (!cancelled) {
                    rp.setGameModeLocal(gm);
                }
                yield cancelled;
            }
            case "player_exp_change" -> {
                if (!hasPaperListeners(PlayerExpChangeEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                int amount = obj.has("amount") ? obj.get("amount").getAsInt() : 0;
                RinePlayer rp = srv.getOrCreatePlayer(name);
                yield callPaper(new PlayerExpChangeEvent(rp.asBukkit(), amount));
            }
            case "player_drop_item" -> {
                if (!hasPaperListeners(PlayerDropItemEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                String itemId = obj.has("item") ? obj.get("item").getAsString() : "minecraft:stone";
                int count = obj.has("count") ? Math.max(1, obj.get("count").getAsInt()) : 1;
                RinePlayer rp = srv.getOrCreatePlayer(name);
                ItemStack stack = safeItemStack(RineWorld.materialFromState(itemId), count);
                Item itemEnt = createItemEntity(srv.worldForDim(rp.getWorld().getName()), NativeBridge.allocEntityId(), stack, rp.getLocation());
                yield callPaper(new PlayerDropItemEvent(rp.asBukkit(), itemEnt));
            }
            case "player_pickup_item" -> {
                boolean hasEnt = hasPaperListeners(EntityPickupItemEvent.getHandlerList());
                boolean hasPl = hasPaperListeners(PlayerPickupItemEvent.getHandlerList());
                if (!hasEnt && !hasPl) yield false;
                String name = obj.get("name").getAsString();
                String itemId = obj.has("item") ? obj.get("item").getAsString() : "minecraft:stone";
                int count = obj.has("count") ? Math.max(1, obj.get("count").getAsInt()) : 1;
                RinePlayer rp = srv.getOrCreatePlayer(name);
                ItemStack stack = safeItemStack(RineWorld.materialFromState(itemId), count);
                Item itemEnt = createItemEntity(srv.worldForDim(rp.getWorld().getName()), NativeBridge.allocEntityId(), stack, rp.getLocation());
                boolean c = false;
                if (hasEnt) c |= callPaper(new EntityPickupItemEvent(rp.asBukkit(), itemEnt, 0));
                if (hasPl) c |= callPaper(new PlayerPickupItemEvent(rp.asBukkit(), itemEnt, 0));
                yield c;
            }
            case "player_swap_hand_items" -> {
                if (!hasPaperListeners(PlayerSwapHandItemsEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                String main = obj.has("main_hand") ? obj.get("main_hand").getAsString() : "minecraft:air";
                String off = obj.has("off_hand") ? obj.get("off_hand").getAsString() : "minecraft:air";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                yield callPaper(new PlayerSwapHandItemsEvent(
                    rp.asBukkit(),
                    safeItemStack(RineWorld.materialFromState(main)),
                    safeItemStack(RineWorld.materialFromState(off))
                ));
            }
            case "redstone_change" -> {
                if (!hasPaperListeners(BlockRedstoneEvent.getHandlerList())) yield false;
                RineWorld w = worldFromEvent(srv, obj, null);
                int x = obj.get("x").getAsInt(), y = obj.get("y").getAsInt(), z = obj.get("z").getAsInt();
                int oldP = obj.has("old_power") ? obj.get("old_power").getAsInt() : 0;
                int newP = obj.has("new_power") ? obj.get("new_power").getAsInt() : 0;
                yield callPaper(new BlockRedstoneEvent(w.getBlockAt(x, y, z), oldP, newP));
            }
            case "sign_change" -> {
                if (!hasPaperListeners(SignChangeEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                RinePlayer rp = srv.getOrCreatePlayer(name);
                RineWorld w = worldFromEvent(srv, obj, rp);
                int x = obj.get("x").getAsInt(), y = obj.get("y").getAsInt(), z = obj.get("z").getAsInt();
                String[] lines = new String[]{"", "", "", ""};
                if (obj.has("lines") && obj.get("lines").isJsonArray()) {
                    JsonArray arr = obj.getAsJsonArray("lines");
                    for (int i = 0; i < 4 && i < arr.size(); i++) lines[i] = arr.get(i).getAsString();
                }
                yield callPaper(new SignChangeEvent(w.getBlockAt(x, y, z), rp.asBukkit(), lines));
            }
            case "projectile_launch" -> {
                if (!hasPaperListeners(ProjectileLaunchEvent.getHandlerList())) yield false;
                int eid = obj.has("entity_id") ? obj.get("entity_id").getAsInt() : 0;
                String et = obj.has("entity_type") ? obj.get("entity_type").getAsString() : "minecraft:arrow";
                RineWorld w = worldFromEvent(srv, obj, null);
                Entity proj = RineEntity.create(w, eid, et, 0, 64, 0);
                yield callPaper(new ProjectileLaunchEvent(proj));
            }
            case "projectile_hit" -> {
                if (!hasPaperListeners(ProjectileHitEvent.getHandlerList())) yield false;
                int eid = obj.has("entity_id") ? obj.get("entity_id").getAsInt() : 0;
                String et = obj.has("entity_type") ? obj.get("entity_type").getAsString() : "minecraft:arrow";
                RineWorld w = worldFromEvent(srv, obj, null);
                Entity e = RineEntity.create(w, eid, et, 0, 64, 0);
                Projectile proj = e instanceof Projectile p ? p : Proxies.implement(Projectile.class, e);
                Entity hitEnt = obj.has("hit_entity") && !obj.get("hit_entity").isJsonNull()
                    ? RineEntity.create(w, obj.get("hit_entity").getAsInt(), "minecraft:pig", 0, 64, 0) : null;
                Block hitBlock = null;
                if (obj.has("hit_block") && obj.get("hit_block").isJsonArray()) {
                    JsonArray bArr = obj.getAsJsonArray("hit_block");
                    if (bArr.size() >= 3) hitBlock = w.getBlockAt(bArr.get(0).getAsInt(), bArr.get(1).getAsInt(), bArr.get(2).getAsInt());
                }
                yield callPaper(new ProjectileHitEvent(proj, hitEnt, hitBlock));
            }
            case "server_list_ping" -> {
                if (!hasPaperListeners(ServerListPingEvent.getHandlerList())) yield false;
                String addr = obj.has("address") ? obj.get("address").getAsString() : "127.0.0.1";
                String motd = obj.has("motd") ? obj.get("motd").getAsString() : "";
                int online = obj.has("online") ? obj.get("online").getAsInt() : 0;
                int max = obj.has("max") ? obj.get("max").getAsInt() : 100;
                yield callPaper(new ServerListPingEvent(parseAddr(addr), Component.text(motd), online, max));
            }
            case "entity_mount" -> {
                if (!hasPaperListeners(EntityMountEvent.getHandlerList())) yield false;
                int eid = obj.has("entity_id") ? obj.get("entity_id").getAsInt() : 0;
                int vid = obj.has("vehicle_id") ? obj.get("vehicle_id").getAsInt() : 0;
                String et = obj.has("entity_type") ? obj.get("entity_type").getAsString() : "minecraft:player";
                String vt = obj.has("vehicle_type") ? obj.get("vehicle_type").getAsString() : "minecraft:boat";
                RineWorld w = worldFromEvent(srv, obj, null);
                yield callPaper(new EntityMountEvent(resolveEventEntity(srv, w, eid, et), resolveEventEntity(srv, w, vid, vt)));
            }
            case "entity_dismount" -> {
                if (!hasPaperListeners(EntityDismountEvent.getHandlerList())) yield false;
                int eid = obj.has("entity_id") ? obj.get("entity_id").getAsInt() : 0;
                int vid = obj.has("vehicle_id") ? obj.get("vehicle_id").getAsInt() : 0;
                String et = obj.has("entity_type") ? obj.get("entity_type").getAsString() : "minecraft:player";
                String vt = obj.has("vehicle_type") ? obj.get("vehicle_type").getAsString() : "minecraft:boat";
                RineWorld w = worldFromEvent(srv, obj, null);
                yield callPaper(new EntityDismountEvent(resolveEventEntity(srv, w, eid, et), resolveEventEntity(srv, w, vid, vt)));
            }
            case "custom_click_action" -> {
                if (!hasPaperListeners(PlayerCustomClickEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                String actionId = obj.has("action_id") ? obj.get("action_id").getAsString() : "minecraft:custom";
                String snbt = obj.has("payload_snbt") && !obj.get("payload_snbt").isJsonNull()
                    ? obj.get("payload_snbt").getAsString() : null;
                RinePlayer rp = srv.getOrCreatePlayer(name);
                Key key = Key.key(actionId.contains(":") ? actionId : "minecraft:" + actionId);
                BinaryTagHolder tag = snbt != null ? BinaryTagHolder.binaryTagHolder(snbt) : null;
                yield callPaper(new PlayerCustomClickEvent(key, rp.getConnection()) {
                    @Override public BinaryTagHolder getTag() { return tag; }
                    @Override public io.papermc.paper.dialog.DialogResponseView getDialogResponseView() { return null; }
                });
            }
            default -> false;
        };
    }

    private static Entity resolveEventEntity(RineServer srv, RineWorld w, int eid, String entityType) {
        if (eid > 0) {
            RinePlayer p = srv.findOnlinePlayerByEid(eid);
            if (p != null) return p.asBukkit();
            net.minecraft.world.entity.Entity nmsEnt = w.nmsLevel().getEntity(eid);
            if (nmsEnt == null) {
                for (net.minecraft.server.level.ServerLevel lvl : srv.nmsServer().getAllLevels()) {
                    nmsEnt = lvl.getEntity(eid);
                    if (nmsEnt != null) break;
                }
            }
            if (nmsEnt != null) {
                Entity bukkitEnt = nmsEnt.getBukkitEntity();
                if (bukkitEnt != null) return bukkitEnt;
            }
        }
        return RineEntity.create(w, eid, entityType, 0, 64, 0);
    }

    private static Item createItemEntity(RineWorld w, int eid, ItemStack stack, Location loc) {
        UUID uid = UUID.nameUUIDFromBytes(("RineItem:" + eid).getBytes(StandardCharsets.UTF_8));
        RinePersistentDataContainer pdc = new RinePersistentDataContainer();
        return Proxies.implement(Item.class, new Object() {
            private ItemStack item = stack;
            private int pickupDelay = 10;
            private volatile boolean valid = true;
            public ItemStack getItemStack() { return item; }
            public void setItemStack(ItemStack s) { this.item = s; }
            public int getPickupDelay() { return pickupDelay; }
            public void setPickupDelay(int d) { this.pickupDelay = d; }
            public EntityType getType() { return EntityType.ITEM; }
            public int getEntityId() { return eid; }
            public UUID getUniqueId() { return uid; }
            public boolean isValid() { return valid; }
            public boolean isDead() { return !valid; }
            public void remove() {
                if (valid) {
                    valid = false;
                    NativeBridge.pushAction(RineJson.action("remove_entity", "entity_id", eid));
                }
            }
            public org.bukkit.persistence.PersistentDataContainer getPersistentDataContainer() { return pdc.asBukkit(); }
            public World getWorld() { return w.asBukkit(); }
            public Location getLocation() { return loc.clone(); }
        });
    }

    private static ClickType resolveClickType(int mode, int button) {
        return switch (mode) {
            case 0 -> button == 1 ? ClickType.RIGHT : ClickType.LEFT;
            case 1 -> button == 1 ? ClickType.SHIFT_RIGHT : ClickType.SHIFT_LEFT;
            case 2 -> button == 40 ? ClickType.SWAP_OFFHAND : ClickType.NUMBER_KEY;
            case 3 -> ClickType.MIDDLE;
            case 4 -> button == 1 ? ClickType.CONTROL_DROP : ClickType.DROP;
            case 6 -> ClickType.DOUBLE_CLICK;
            default -> ClickType.UNKNOWN;
        };
    }

    private static InventoryAction resolveInventoryAction(ClickType ct) {
        return switch (ct) {
            case LEFT -> InventoryAction.PICKUP_ALL;
            case RIGHT -> InventoryAction.PICKUP_HALF;
            case SHIFT_LEFT, SHIFT_RIGHT -> InventoryAction.MOVE_TO_OTHER_INVENTORY;
            case DROP, CONTROL_DROP -> InventoryAction.DROP_ALL_SLOT;
            case SWAP_OFFHAND, NUMBER_KEY -> InventoryAction.HOTBAR_SWAP;
            case MIDDLE -> InventoryAction.CLONE_STACK;
            default -> InventoryAction.NOTHING;
        };
    }

    private static GameMode parseGameMode(String s) {
        if (s == null) return GameMode.SURVIVAL;
        return switch (s.toLowerCase()) {
            case "creative", "1" -> GameMode.CREATIVE;
            case "adventure", "2" -> GameMode.ADVENTURE;
            case "spectator", "3" -> GameMode.SPECTATOR;
            default -> GameMode.SURVIVAL;
        };
    }

    private static UUID parseUuid(String raw, String fallbackName) {
        try {
            if (raw != null && !raw.isEmpty()) return UUID.fromString(raw);
        } catch (IllegalArgumentException ignored) {}
        return UUID.nameUUIDFromBytes(("OfflinePlayer:" + fallbackName).getBytes(StandardCharsets.UTF_8));
    }

    private static InetAddress parseAddr(String raw) {
        try {
            if (raw == null || raw.isEmpty()) return InetAddress.getByName("127.0.0.1");
            String host = raw.contains(":") ? raw.substring(0, raw.lastIndexOf(':')) : raw;
            return InetAddress.getByName(host);
        } catch (Exception ignored) {
            return InetAddress.getLoopbackAddress();
        }
    }

    private static InetSocketAddress parseSocketAddr(String raw) {
        try {
            if (raw == null || raw.isBlank()) return new InetSocketAddress("127.0.0.1", 0);
            int colon = raw.lastIndexOf(':');
            if (colon > 0) {
                String host = raw.substring(0, colon);
                int port = Integer.parseInt(raw.substring(colon + 1));
                return new InetSocketAddress(host, port);
            }
            return new InetSocketAddress(raw, 0);
        } catch (Throwable ignored) {
            return new InetSocketAddress("127.0.0.1", 0);
        }
    }

    private static EntityDamageEvent.DamageCause parseDamageCause(String raw) {
        String s = raw == null ? "" : raw.startsWith("minecraft:") ? raw.substring(10) : raw;
        return switch (s.toLowerCase()) {
            case "player", "mob", "entity_attack", "player_attack", "mob_attack" -> EntityDamageEvent.DamageCause.ENTITY_ATTACK;
            case "fall" -> EntityDamageEvent.DamageCause.FALL;
            case "fire", "in_fire" -> EntityDamageEvent.DamageCause.FIRE;
            case "on_fire" -> EntityDamageEvent.DamageCause.FIRE_TICK;
            case "lava" -> EntityDamageEvent.DamageCause.LAVA;
            case "drown" -> EntityDamageEvent.DamageCause.DROWNING;
            case "explosion", "player_explosion" -> EntityDamageEvent.DamageCause.ENTITY_EXPLOSION;
            case "magic", "indirect_magic" -> EntityDamageEvent.DamageCause.MAGIC;
            case "void", "out_of_world" -> EntityDamageEvent.DamageCause.VOID;
            case "starve" -> EntityDamageEvent.DamageCause.STARVATION;
            case "arrow", "trident", "thrown" -> EntityDamageEvent.DamageCause.PROJECTILE;
            default -> EntityDamageEvent.DamageCause.CUSTOM;
        };
    }

    private static boolean routeLegacy(String[] f) {
        if (f.length == 0) return false;
        EventBus bus = EventBus.get();
        RineServer srv = RineServer.get();
        switch (f[0]) {
            case "join" -> {
                String name = f[1];
                String uuid = f.length > 2 ? f[2] : "";
                InetSocketAddress parsedAddr = (f.length > 3 && !f[3].isBlank()) ? parseSocketAddr(f[3]) : null;
                rine.api.Server.get().trackJoin(name);
                RinePlayer rp = srv.trackJoin(name, uuid, parsedAddr);
                if (f.length > 4 && !f[4].isBlank()) rp.setLocale(f[4]);
                if (f.length > 5 && !f[5].isBlank()) rp.setClientBrandName(f[5]);
                boolean c = false;
                if (bus.has(JoinEvent.class)) c |= bus.dispatch(new JoinEvent(name, uuid));
                if (hasPaperListeners(PlayerJoinEvent.getHandlerList())) {
                    c |= callPaper(new PlayerJoinEvent(rp.asBukkit(), Component.text(name + " joined the game")));
                }
                return c;
            }
            case "quit" -> {
                String name = f[1];
                RinePlayer rp = srv.getOrCreatePlayer(name);
                boolean c = false;
                if (bus.has(QuitEvent.class)) c |= bus.dispatch(new QuitEvent(name));
                if (hasPaperListeners(PlayerQuitEvent.getHandlerList())) {
                    c |= callPaper(new PlayerQuitEvent(rp.asBukkit(), Component.text(name + " left the game")));
                }
                rine.api.Server.get().trackQuit(name);
                srv.trackQuit(name);
                return c;
            }
            case "chat" -> {
                String name = f[1];
                String msg = f.length > 2 ? f[2] : "";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                boolean c = false;
                if (bus.has(ChatEvent.class)) c |= bus.dispatch(new ChatEvent(name, msg));
                if (hasPaperListeners(AsyncPlayerChatEvent.getHandlerList())) {
                    c |= callPaper(new AsyncPlayerChatEvent(true, rp.asBukkit(), msg, new HashSet<>(srv.getOnlinePlayers())));
                }
                if (hasPaperListeners(AsyncChatEvent.getHandlerList())) {
                    Component comp = Component.text(msg);
                    Set<Audience> viewers = new HashSet<>(srv.getOnlinePlayers());
                    c |= callPaper(new AsyncChatEvent(
                        true,
                        rp.asBukkit(),
                        viewers,
                        ChatRenderer.defaultRenderer(),
                        comp,
                        comp,
                        SignedMessage.system(msg, comp)
                    ));
                }
                return c;
            }
            case "command" -> {
                String name = f[1];
                String line = f.length > 2 ? f[2] : "";
                CommandSender sender = isConsoleSenderName(name)
                    ? srv.getConsoleSender()
                    : srv.getOrCreatePlayer(name).asBukkit();
                return dispatchCommand(srv, sender, line);
            }
            case "break" -> {
                String name = f[1];
                int x = Integer.parseInt(f[2]), y = Integer.parseInt(f[3]), z = Integer.parseInt(f[4]);
                String block = f.length > 5 ? f[5] : "minecraft:air";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                String dim = f.length > 6 && !f[6].isBlank() ? f[6] : rp.getWorld().getName();
                boolean c = false;
                if (bus.has(rine.api.BlockBreakEvent.class)) {
                    c |= bus.dispatch(new rine.api.BlockBreakEvent(name, x, y, z, block));
                }
                if (hasPaperListeners(BlockBreakEvent.getHandlerList())) {
                    Block b = srv.worldForDim(dim).createBlock(x, y, z, block);
                    c |= callPaper(new BlockBreakEvent(b, rp.asBukkit()));
                }
                return c;
            }
            case "place" -> {
                String name = f[1];
                int x = Integer.parseInt(f[2]), y = Integer.parseInt(f[3]), z = Integer.parseInt(f[4]);
                String block = f.length > 5 ? f[5] : "minecraft:air";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                String dim = f.length > 6 && !f[6].isBlank() ? f[6] : rp.getWorld().getName();
                boolean c = false;
                if (bus.has(rine.api.BlockPlaceEvent.class)) {
                    c |= bus.dispatch(new rine.api.BlockPlaceEvent(name, x, y, z, block));
                }
                if (hasPaperListeners(BlockPlaceEvent.getHandlerList())) {
                    Block b = srv.worldForDim(dim).createBlock(x, y, z, block);
                    c |= callPaper(new BlockPlaceEvent(b, b.getState(), b, safeItemStack(RineWorld.materialFromState(block)), rp.asBukkit(), true, EquipmentSlot.HAND));
                }
                return c;
            }
            default -> {
                return false;
            }
        }
    }
}
