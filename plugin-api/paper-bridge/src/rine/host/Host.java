package rine.host;

import com.google.gson.JsonObject;
import io.papermc.paper.chat.ChatRenderer;
import io.papermc.paper.event.player.AsyncChatEvent;
import io.papermc.paper.plugin.bootstrap.BootstrapContext;
import io.papermc.paper.plugin.bootstrap.PluginBootstrap;
import net.kyori.adventure.audience.Audience;
import net.kyori.adventure.chat.SignedMessage;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.serializer.plain.PlainTextComponentSerializer;
import org.bukkit.Bukkit;
import org.bukkit.ExplosionResult;
import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.command.PluginCommand;
import org.bukkit.damage.DamageSource;
import org.bukkit.damage.DamageType;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Player;
import org.bukkit.event.Cancellable;
import org.bukkit.event.Event;
import org.bukkit.event.HandlerList;
import org.bukkit.event.block.Action;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.block.BlockExplodeEvent;
import org.bukkit.event.block.BlockPlaceEvent;
import org.bukkit.event.entity.EntityDamageByEntityEvent;
import org.bukkit.event.entity.EntityDamageEvent;
import org.bukkit.event.entity.EntityDeathEvent;
import org.bukkit.event.entity.EntityExplodeEvent;
import org.bukkit.event.entity.EntitySpawnEvent;
import org.bukkit.event.entity.PlayerDeathEvent;
import org.bukkit.event.inventory.ClickType;
import org.bukkit.event.inventory.InventoryAction;
import org.bukkit.event.inventory.InventoryClickEvent;
import org.bukkit.event.inventory.InventoryCloseEvent;
import org.bukkit.event.inventory.InventoryOpenEvent;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.event.player.AsyncPlayerChatEvent;
import org.bukkit.event.player.AsyncPlayerPreLoginEvent;
import org.bukkit.event.player.PlayerCommandPreprocessEvent;
import org.bukkit.event.player.PlayerInteractEntityEvent;
import org.bukkit.event.player.PlayerInteractEvent;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.event.player.PlayerLoginEvent;
import org.bukkit.event.player.PlayerMoveEvent;
import org.bukkit.event.player.PlayerQuitEvent;
import org.bukkit.event.player.PlayerRespawnEvent;
import org.bukkit.event.player.PlayerTeleportEvent;
import org.bukkit.event.weather.ThunderChangeEvent;
import org.bukkit.event.weather.WeatherChangeEvent;
import org.bukkit.event.world.ChunkLoadEvent;
import org.bukkit.event.world.ChunkUnloadEvent;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryView;
import org.bukkit.inventory.ItemStack;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.PluginDescriptionFile;
import org.bukkit.plugin.java.JavaPlugin;
import rine.api.ChatEvent;
import rine.api.CommandEvent;
import rine.api.CommandHandler;
import rine.api.EventBus;
import rine.api.JoinEvent;
import rine.api.Lifecycle;
import rine.api.Log;
import rine.api.QuitEvent;
import rine.api.Wire;
import rine.paper.NativeBridge;
import rine.paper.Proxies;
import rine.paper.RineEntity;
import rine.paper.RineJson;
import rine.paper.RineLibraryResolver;
import rine.paper.RinePlayer;
import rine.paper.RinePluginClassLoader;
import rine.paper.RinePluginLoader;
import rine.paper.RineServer;
import rine.paper.RineWorld;
import rine.paper.spi.RineClassLoaderStorage;

import java.io.File;
import java.io.InputStream;
import java.lang.reflect.Constructor;
import java.net.InetAddress;
import java.net.URL;
import java.net.URLClassLoader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.jar.JarEntry;
import java.util.jar.JarFile;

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
    public static final long MASK_PLAYER_TELEPORT = 1L << 12;
    public static final long MASK_INVENTORY_OPEN = 1L << 15;
    public static final long MASK_PLAYER_PRE_LOGIN = 1L << 18;
    public static final long MASK_PLAYER_LOGIN = 1L << 19;
    public static final long MASK_INTERACT_ENTITY = 1L << 20;
    public static final long MASK_PLAYER_TOGGLE_SNEAK = 1L << 21;

    private static final List<JavaPlugin> PAPER_PLUGINS = new ArrayList<>();
    private static final List<Lifecycle> RINE_PLUGINS = new ArrayList<>();
    private static final Set<String> REGISTERED_COMMANDS = new LinkedHashSet<>();

    private Host() {}

    public static void init(String[] jarPaths) {
        RineServer.initIfNeeded();
        // Pre-warm Paper Adventure/Chat, sync event, and Netty packet classes off-tick
        // so the first synchronous event or packet interception never exceeds the 50ms
        // sync budget due to cold classloading.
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
    }

    private static void loadCandidate(RinePluginLoader.Candidate cand) throws Exception {
        File jarFile = cand.jarPath().toFile();
        if (cand.kind() == RinePluginLoader.Kind.RINE) {
            loadRinePlugin(jarFile, cand.desc());
            return;
        }
        loadPaperPlugin(jarFile, cand.desc(), cand.bootstrapper(), cand.libraries());
    }

    private static void loadPaperPlugin(File jarFile, PluginDescriptionFile desc, String bootstrapper, List<String> libraries) throws Exception {
        RineServer srv = RineServer.get();
        File pluginsDir = jarFile.getParentFile();
        File dataFolder = new File(pluginsDir, desc.getName());
        List<URL> libUrls = RineLibraryResolver.resolve(libraries, pluginsDir);
        RinePluginClassLoader loader = new RinePluginClassLoader(
            Host.class.getClassLoader(), desc, dataFolder, jarFile, srv, libUrls
        );
        if (bootstrapper != null && !bootstrapper.isBlank()) {
            try {
                Class<?> bsClass = Class.forName(bootstrapper, true, loader);
                Object bsObj = bsClass.getDeclaredConstructor().newInstance();
                if (bsObj instanceof PluginBootstrap pb) {
                    BootstrapContext ctx = Proxies.implement(BootstrapContext.class, new Object() {
                        public io.papermc.paper.plugin.configuration.PluginMeta getPluginMeta() { return desc; }
                        public Path getDataDirectory() { return dataFolder.toPath(); }
                        public Path getPluginSource() { return jarFile.toPath(); }
                    });
                    pb.bootstrap(ctx);
                }
            } catch (Throwable t) {
                Log.error("paper-plugin bootstrapper failed for " + desc.getName(), t);
            }
        }
        Class<?> mainClass = Class.forName(desc.getMain(), true, loader);
        Object instance = mainClass.getDeclaredConstructor().newInstance();
        if (instance instanceof JavaPlugin jp) {
            srv.pluginManagerImpl().addPlugin(jp);
            registerPluginCommands(srv, jp, desc);
            PAPER_PLUGINS.add(jp);
            try {
                jp.onLoad();
                java.lang.reflect.Method setEnabled = JavaPlugin.class.getDeclaredMethod("setEnabled", boolean.class);
                setEnabled.setAccessible(true);
                setEnabled.invoke(jp, true);
                Log.info("enabled Paper plugin " + desc.getName() + " v" + desc.getVersion());
            } catch (Throwable t) {
                Log.error("onEnable failed for " + desc.getName(), t);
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

    private static void registerPluginCommands(RineServer srv, JavaPlugin plugin, PluginDescriptionFile desc) {
        Map<String, Map<String, Object>> cmds = desc.getCommands();
        if (cmds == null || cmds.isEmpty()) return;
        try {
            Constructor<PluginCommand> ctor = PluginCommand.class.getDeclaredConstructor(String.class, Plugin.class);
            ctor.setAccessible(true);
            for (String cmdName : cmds.keySet()) {
                PluginCommand pc = ctor.newInstance(cmdName, plugin);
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

    /**
     * Called by Rust over JNI when a plugin has injected a custom Netty handler.
     * Returns `null` to cancel, `byte[0]` to allow unchanged, or modified bytes to replace.
     */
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
        List<String> out = new ArrayList<>();
        Collections.addAll(out, rine.api.Server.get().drainActions());
        out.addAll(NativeBridge.drainFallbackActions());
        return out.toArray(new String[0]);
    }

    public static String[] commands() {
        Set<String> names = new LinkedHashSet<>(rine.api.Server.get().commandNames());
        names.addAll(REGISTERED_COMMANDS);
        return names.toArray(new String[0]);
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
        if (bus.has(CommandEvent.class) || hasPaperListeners(PlayerCommandPreprocessEvent.getHandlerList())) {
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
        if (hasPaperListeners(InventoryClickEvent.getHandlerList())) {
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
        if (hasPaperListeners(PlayerTeleportEvent.getHandlerList())) {
            mask |= MASK_PLAYER_TELEPORT;
        }
        if (hasPaperListeners(InventoryOpenEvent.getHandlerList())) {
            mask |= MASK_INVENTORY_OPEN;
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
        if (hasPaperListeners(org.bukkit.event.player.PlayerToggleSneakEvent.getHandlerList())) {
            mask |= MASK_PLAYER_TOGGLE_SNEAK;
        }
        return mask;
    }

    private static boolean hasPaperListeners(HandlerList hl) {
        return hl != null && hl.getRegisteredListeners().length > 0;
    }

    public static void shutdown() {
        for (JavaPlugin jp : PAPER_PLUGINS) {
            try { jp.onDisable(); } catch (Throwable t) { Log.error("onDisable failed for " + jp.getName(), t); }
        }
        PAPER_PLUGINS.clear();
        RineServer.get().messengerImpl().clear();
        for (Lifecycle lc : RINE_PLUGINS) {
            try { lc.disable(); } catch (Throwable t) { Log.error("onDisable failed", t); }
        }
        RINE_PLUGINS.clear();
        REGISTERED_COMMANDS.clear();
        HandlerList.unregisterAll();
        RineClassLoaderStorage.clearLoaders();
        RineServer.get().schedulerImpl().shutdown();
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

    private static boolean callPaper(Event ev) {
        RineServer.get().pluginManagerImpl().callEvent(ev);
        return ev instanceof Cancellable c && c.isCancelled();
    }

    private static boolean routeJson(JsonObject obj) {
        String kind = obj.has("event") ? obj.get("event").getAsString() : "";
        RineServer srv = RineServer.get();
        return switch (kind) {
            case "server_tick" -> {
                long tick = obj.has("tick") ? obj.get("tick").getAsLong() : 0L;
                srv.nmsServer().setTickCount((int) tick);
                srv.schedulerImpl().tick(tick);
                yield false;
            }
            case "move" -> {
                String name = obj.get("name").getAsString();
                String dim = obj.has("dim") ? obj.get("dim").getAsString() : "minecraft:overworld";
                RineWorld w = srv.worldForDim(dim);
                RinePlayer rp = srv.getOrCreatePlayer(name);
                Location from = rp.getLocation();
                var toArr = obj.getAsJsonArray("to");
                double tx = toArr.get(0).getAsDouble(), ty = toArr.get(1).getAsDouble(), tz = toArr.get(2).getAsDouble();
                float yaw = obj.get("yaw").getAsFloat(), pitch = obj.get("pitch").getAsFloat();
                rp.updatePos(w, tx, ty, tz, yaw, pitch);
                if (hasPaperListeners(PlayerMoveEvent.getHandlerList())) {
                    yield callPaper(new PlayerMoveEvent(rp.asBukkit(), from, rp.getLocation()));
                }
                yield false;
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
                RineWorld w = srv.worldForDim("minecraft:overworld");
                Entity ent = RineEntity.create(w, eid, et, 0, 64, 0);
                EntityDamageEvent.DamageCause cause = parseDamageCause(causeStr);
                if (attacker != null && !attacker.isEmpty()) {
                    RinePlayer damager = srv.getOrCreatePlayer(attacker);
                    yield callPaper(new EntityDamageByEntityEvent(damager.asBukkit(), ent, cause, DamageSource.builder(DamageType.GENERIC).build(), amount));
                }
                yield callPaper(new EntityDamageEvent(ent, cause, DamageSource.builder(DamageType.GENERIC).build(), amount));
            }
            case "entity_death" -> {
                if (!hasPaperListeners(EntityDeathEvent.getHandlerList())) yield false;
                int eid = obj.has("entity_id") ? obj.get("entity_id").getAsInt() : 0;
                String et = obj.has("entity_type") ? obj.get("entity_type").getAsString() : "minecraft:pig";
                LivingEntity ent = RineEntity.createLiving(srv.worldForDim("minecraft:overworld"), eid, et, 0, 64, 0);
                yield callPaper(new EntityDeathEvent(ent, DamageSource.builder(DamageType.GENERIC).build(), new ArrayList<>(), 0));
            }
            case "player_death" -> {
                if (!hasPaperListeners(PlayerDeathEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                String msg = obj.has("message") ? obj.get("message").getAsString() : "";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                yield callPaper(new PlayerDeathEvent(
                    rp.asBukkit(),
                    DamageSource.builder(DamageType.GENERIC).build(),
                    new ArrayList<>(),
                    0,
                    Component.text(msg),
                    false
                ));
            }
            case "inventory_click" -> {
                if (!hasPaperListeners(InventoryClickEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                int slot = obj.has("slot") ? obj.get("slot").getAsInt() : 0;
                int button = obj.has("button") ? obj.get("button").getAsInt() : 0;
                String item = obj.has("item") ? obj.get("item").getAsString() : "minecraft:air";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                ItemStack stack = new ItemStack(RineWorld.materialFromState(item));
                Inventory inv = Proxies.implement(Inventory.class, new Object() {
                    public int getSize() { return 54; }
                    public ItemStack getItem(int idx) { return idx == slot ? stack : null; }
                });
                InventoryView view = Proxies.implement(InventoryView.class, new Object() {
                    public Inventory getTopInventory() { return inv; }
                    public Inventory getBottomInventory() { return inv; }
                    public Player getPlayer() { return rp.asBukkit(); }
                    public InventoryType getType() { return InventoryType.CHEST; }
                    public ItemStack getItem(int rawSlot) { return rawSlot == slot ? stack : null; }
                    public int convertSlot(int rawSlot) { return rawSlot; }
                });
                ClickType ct = button == 1 ? ClickType.RIGHT : ClickType.LEFT;
                yield callPaper(new InventoryClickEvent(view, InventoryType.SlotType.CONTAINER, slot, ct, InventoryAction.PICKUP_ALL));
            }
            case "entity_spawn" -> {
                if (!hasPaperListeners(EntitySpawnEvent.getHandlerList())) yield false;
                int eid = obj.has("entity_id") ? obj.get("entity_id").getAsInt() : 0;
                String et = obj.has("entity_type") ? obj.get("entity_type").getAsString() : "minecraft:pig";
                String dim = obj.has("dim") ? obj.get("dim").getAsString() : "minecraft:overworld";
                double x = obj.has("x") ? obj.get("x").getAsDouble() : 0.0;
                double y = obj.has("y") ? obj.get("y").getAsDouble() : 64.0;
                double z = obj.has("z") ? obj.get("z").getAsDouble() : 0.0;
                Entity ent = RineEntity.create(srv.worldForDim(dim), eid, et, x, y, z);
                yield callPaper(new EntitySpawnEvent(ent));
            }
            case "explosion" -> {
                boolean hasBlock = hasPaperListeners(BlockExplodeEvent.getHandlerList());
                boolean hasEntity = hasPaperListeners(EntityExplodeEvent.getHandlerList());
                if (!hasBlock && !hasEntity) yield false;
                String dim = obj.has("dim") ? obj.get("dim").getAsString() : "minecraft:overworld";
                double dx = obj.has("x") ? obj.get("x").getAsDouble() : 0.0;
                double dy = obj.has("y") ? obj.get("y").getAsDouble() : 64.0;
                double dz = obj.has("z") ? obj.get("z").getAsDouble() : 0.0;
                RineWorld w = srv.worldForDim(dim);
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
                String dim = obj.has("dim") ? obj.get("dim").getAsString() : "minecraft:overworld";
                boolean raining = obj.has("raining") && obj.get("raining").getAsBoolean();
                boolean thundering = obj.has("thundering") && obj.get("thundering").getAsBoolean();
                World w = srv.worldForDim(dim).asBukkit();
                boolean c = false;
                if (hasPaperListeners(WeatherChangeEvent.getHandlerList())) {
                    c |= callPaper(new WeatherChangeEvent(w, raining));
                }
                if (hasPaperListeners(ThunderChangeEvent.getHandlerList())) {
                    c |= callPaper(new ThunderChangeEvent(w, thundering));
                }
                yield c;
            }
            case "chunk_load" -> {
                if (!hasPaperListeners(ChunkLoadEvent.getHandlerList())) yield false;
                String dim = obj.has("dim") ? obj.get("dim").getAsString() : "minecraft:overworld";
                int cx = obj.has("cx") ? obj.get("cx").getAsInt() : 0;
                int cz = obj.has("cz") ? obj.get("cz").getAsInt() : 0;
                boolean isNew = obj.has("is_new") && obj.get("is_new").getAsBoolean();
                yield callPaper(new ChunkLoadEvent(srv.worldForDim(dim).getChunkAt(cx, cz), isNew));
            }
            case "chunk_unload" -> {
                if (!hasPaperListeners(ChunkUnloadEvent.getHandlerList())) yield false;
                String dim = obj.has("dim") ? obj.get("dim").getAsString() : "minecraft:overworld";
                int cx = obj.has("cx") ? obj.get("cx").getAsInt() : 0;
                int cz = obj.has("cz") ? obj.get("cz").getAsInt() : 0;
                yield callPaper(new ChunkUnloadEvent(srv.worldForDim(dim).getChunkAt(cx, cz)));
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
                RinePlayer rp = srv.trackJoin(name, uuidStr);
                PlayerLoginEvent ev = new PlayerLoginEvent(rp.asBukkit(), host, parseAddr(addrStr));
                srv.pluginManagerImpl().callEvent(ev);
                yield ev.getResult() != PlayerLoginEvent.Result.ALLOWED;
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
                Action action = switch (actStr.toLowerCase()) {
                    case "left_click_block" -> Action.LEFT_CLICK_BLOCK;
                    case "left_click_air" -> Action.LEFT_CLICK_AIR;
                    case "right_click_air" -> Action.RIGHT_CLICK_AIR;
                    case "physical" -> Action.PHYSICAL;
                    default -> Action.RIGHT_CLICK_BLOCK;
                };
                Block b = srv.worldForDim("minecraft:overworld").getBlockAt(x, y, z);
                EquipmentSlot slot = "off_hand".equalsIgnoreCase(hand) ? EquipmentSlot.OFF_HAND : EquipmentSlot.HAND;
                yield callPaper(new PlayerInteractEvent(rp.asBukkit(), action, new ItemStack(RineWorld.materialFromState(item)), b, BlockFace.UP, slot));
            }
            case "player_interact_entity" -> {
                if (!hasPaperListeners(PlayerInteractEntityEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                int eid = obj.has("entity_id") ? obj.get("entity_id").getAsInt() : 0;
                String et = obj.has("entity_type") ? obj.get("entity_type").getAsString() : "minecraft:villager";
                String hand = obj.has("hand") ? obj.get("hand").getAsString() : "main_hand";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                Entity ent = RineEntity.create(srv.worldForDim("minecraft:overworld"), eid, et, 0, 64, 0);
                EquipmentSlot slot = "off_hand".equalsIgnoreCase(hand) ? EquipmentSlot.OFF_HAND : EquipmentSlot.HAND;
                yield callPaper(new PlayerInteractEntityEvent(rp.asBukkit(), ent, slot));
            }
            case "player_teleport" -> {
                if (!hasPaperListeners(PlayerTeleportEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                String fromDim = obj.has("from_dim") ? obj.get("from_dim").getAsString() : "minecraft:overworld";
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
                String dim = obj.has("dim") ? obj.get("dim").getAsString() : "minecraft:overworld";
                double x = obj.has("x") ? obj.get("x").getAsDouble() : 0.0;
                double y = obj.has("y") ? obj.get("y").getAsDouble() : 64.0;
                double z = obj.has("z") ? obj.get("z").getAsDouble() : 0.0;
                RinePlayer rp = srv.getOrCreatePlayer(name);
                Location loc = new Location(srv.worldForDim(dim).asBukkit(), x, y, z);
                yield callPaper(new PlayerRespawnEvent(rp.asBukkit(), loc, false));
            }
            case "inventory_open" -> {
                if (!hasPaperListeners(InventoryOpenEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                int size = obj.has("size") ? obj.get("size").getAsInt() : 27;
                String title = obj.has("title") ? obj.get("title").getAsString() : "";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                Inventory inv = srv.createInventory(rp.asBukkit(), Math.max(9, size), title);
                InventoryView view = Proxies.implement(InventoryView.class, new Object() {
                    public Inventory getTopInventory() { return inv; }
                    public Inventory getBottomInventory() { return rp.getInventory(); }
                    public Player getPlayer() { return rp.asBukkit(); }
                    public InventoryType getType() { return InventoryType.CHEST; }
                    public String getTitle() { return title; }
                });
                yield callPaper(new InventoryOpenEvent(view));
            }
            case "inventory_close" -> {
                if (!hasPaperListeners(InventoryCloseEvent.getHandlerList())) yield false;
                String name = obj.get("name").getAsString();
                String title = obj.has("title") ? obj.get("title").getAsString() : "";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                Inventory inv = srv.createInventory(rp.asBukkit(), 27, title);
                InventoryView view = Proxies.implement(InventoryView.class, new Object() {
                    public Inventory getTopInventory() { return inv; }
                    public Inventory getBottomInventory() { return rp.getInventory(); }
                    public Player getPlayer() { return rp.asBukkit(); }
                    public InventoryType getType() { return InventoryType.CHEST; }
                    public String getTitle() { return title; }
                });
                yield callPaper(new InventoryCloseEvent(view));
            }
            case "plugin_message" -> {
                String player = obj.get("player").getAsString();
                String channel = obj.get("channel").getAsString();
                String b64 = obj.has("payload_b64") ? obj.get("payload_b64").getAsString() : "";
                byte[] data = java.util.Base64.getDecoder().decode(b64);
                RinePlayer rp = srv.getOrCreatePlayer(player);
                srv.messengerImpl().dispatchIncomingMessage(rp.asBukkit(), channel, data);
                yield false;
            }
            case "player_toggle_sneak" -> {
                String name = obj.get("name").getAsString();
                boolean sneaking = obj.has("sneaking") && obj.get("sneaking").getAsBoolean();
                RinePlayer rp = srv.getOrCreatePlayer(name);
                rp.setSneaking(sneaking);
                if (!hasPaperListeners(org.bukkit.event.player.PlayerToggleSneakEvent.getHandlerList())) yield false;
                yield callPaper(new org.bukkit.event.player.PlayerToggleSneakEvent(rp.asBukkit(), sneaking));
            }
            default -> false;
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
            return InetAddress.getByName(raw == null || raw.isEmpty() ? "127.0.0.1" : raw);
        } catch (Exception ignored) {
            return InetAddress.getLoopbackAddress();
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
                rine.api.Server.get().trackJoin(name);
                RinePlayer rp = srv.trackJoin(name, uuid);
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
                String bare = line.startsWith("/") ? line.substring(1) : line;
                RinePlayer rp = srv.getOrCreatePlayer(name);
                if (hasPaperListeners(PlayerCommandPreprocessEvent.getHandlerList())) {
                    if (callPaper(new PlayerCommandPreprocessEvent(rp.asBukkit(), line))) return true;
                }
                String[] parts = bare.trim().split("\\s+");
                if (parts.length > 0 && !parts[0].isEmpty()) {
                    srv.commandMapImpl().dispatch(rp.asBukkit(), bare);
                }
                if (bus.has(CommandEvent.class)) {
                    return bus.dispatch(new CommandEvent(name, line));
                }
                return false;
            }
            case "break" -> {
                String name = f[1];
                int x = Integer.parseInt(f[2]), y = Integer.parseInt(f[3]), z = Integer.parseInt(f[4]);
                String block = f.length > 5 ? f[5] : "minecraft:air";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                boolean c = false;
                if (bus.has(rine.api.BlockBreakEvent.class)) {
                    c |= bus.dispatch(new rine.api.BlockBreakEvent(name, x, y, z, block));
                }
                if (hasPaperListeners(BlockBreakEvent.getHandlerList())) {
                    Block b = srv.worldForDim("minecraft:overworld").createBlock(x, y, z, block);
                    c |= callPaper(new BlockBreakEvent(b, rp.asBukkit()));
                }
                return c;
            }
            case "place" -> {
                String name = f[1];
                int x = Integer.parseInt(f[2]), y = Integer.parseInt(f[3]), z = Integer.parseInt(f[4]);
                String block = f.length > 5 ? f[5] : "minecraft:air";
                RinePlayer rp = srv.getOrCreatePlayer(name);
                boolean c = false;
                if (bus.has(rine.api.BlockPlaceEvent.class)) {
                    c |= bus.dispatch(new rine.api.BlockPlaceEvent(name, x, y, z, block));
                }
                if (hasPaperListeners(BlockPlaceEvent.getHandlerList())) {
                    Block b = srv.worldForDim("minecraft:overworld").createBlock(x, y, z, block);
                    c |= callPaper(new BlockPlaceEvent(b, null, b, new ItemStack(RineWorld.materialFromState(block)), rp.asBukkit(), true, EquipmentSlot.HAND));
                }
                return c;
            }
            default -> {
                return false;
            }
        }
    }
}
