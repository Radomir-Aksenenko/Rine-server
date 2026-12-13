package rine.paper;

import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.serializer.gson.GsonComponentSerializer;
import net.minecraft.server.dedicated.DedicatedServer;
import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.OfflinePlayer;
import org.bukkit.Server;
import org.bukkit.UnsafeValues;
import org.bukkit.World;
import org.bukkit.block.data.BlockData;
import org.bukkit.boss.BarColor;
import org.bukkit.boss.BarFlag;
import org.bukkit.boss.BarStyle;
import org.bukkit.boss.BossBar;
import org.bukkit.boss.KeyedBossBar;
import org.bukkit.command.CommandSender;
import org.bukkit.command.ConsoleCommandSender;
import org.bukkit.command.PluginCommand;
import org.bukkit.command.SimpleCommandMap;
import org.bukkit.craftbukkit.CraftServer;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.entity.Player;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.ItemFactory;
import org.bukkit.inventory.ItemFlag;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.ArmorMeta;
import org.bukkit.inventory.meta.BannerMeta;
import org.bukkit.inventory.meta.BlockStateMeta;
import org.bukkit.inventory.meta.BookMeta;
import org.bukkit.inventory.meta.BundleMeta;
import org.bukkit.inventory.meta.ColorableArmorMeta;
import org.bukkit.inventory.meta.CompassMeta;
import org.bukkit.inventory.meta.CrossbowMeta;
import org.bukkit.inventory.meta.EnchantmentStorageMeta;
import org.bukkit.inventory.meta.FireworkMeta;
import org.bukkit.inventory.meta.ItemMeta;
import org.bukkit.inventory.meta.KnowledgeBookMeta;
import org.bukkit.inventory.meta.LeatherArmorMeta;
import org.bukkit.inventory.meta.MapMeta;
import org.bukkit.inventory.meta.MusicInstrumentMeta;
import org.bukkit.inventory.meta.OminousBottleMeta;
import org.bukkit.inventory.meta.PotionMeta;
import org.bukkit.inventory.meta.ShieldMeta;
import org.bukkit.inventory.meta.SkullMeta;
import org.bukkit.inventory.meta.SpawnEggMeta;
import org.bukkit.inventory.meta.trim.ArmorTrim;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.plugin.PluginManager;
import org.bukkit.plugin.ServicesManager;
import org.bukkit.plugin.SimplePluginManager;
import org.bukkit.plugin.SimpleServicesManager;
import org.bukkit.plugin.messaging.Messenger;
import org.bukkit.scheduler.BukkitScheduler;
import org.bukkit.scoreboard.ScoreboardManager;

import java.io.File;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.Consumer;
import java.util.logging.Logger;

interface RineItemMetaProxy {
    RineServer.SimpleItemMeta rineItemMetaDelegate();
}

/**
 * Official Paper 26.3 `org.bukkit.Server` backend for Rine.
 * Provides real `SimplePluginManager`, `SimpleServicesManager`, `SimpleCommandMap`,
 * L1-cached `RinePlayer`/`RineWorld` maps, and direct `NativeBridge` actions.
 */
@SuppressWarnings("deprecation")
public final class RineServer {
    private static volatile RineServer INSTANCE;

    private final Server bukkitServer;
    private final DedicatedServer nmsServer;
    private final Logger logger = Logger.getLogger("Rine");
    private final SimpleCommandMap commandMap;
    private final RinePluginManager pluginManager = new RinePluginManager();
    private final RineMessenger messenger = new RineMessenger();
    private final SimpleServicesManager servicesManager = new SimpleServicesManager();
    private final RineScheduler scheduler = new RineScheduler();
    private final RinePaperSchedulers paperSchedulers = new RinePaperSchedulers(scheduler);
    private final RineScoreboardManager scoreboardManager = new RineScoreboardManager();
    private final RineMobGoals mobGoals = new RineMobGoals();
    private volatile long lastStatsMs = 0L;
    private volatile double cachedTps = 20.0;
    private volatile double cachedMspt = 1.0;
    private volatile boolean cachedOnlineMode = true;
    private volatile int cachedPort = 25565;
    private volatile int cachedMaxPlayers = 100;
    private volatile String cachedMotd = "A Rine Minecraft Server";
    private final ConsoleCommandSender consoleSender;
    private final ItemFactory itemFactory;
    private final UnsafeValues unsafeValues;
    private final Thread primaryThread;
    private final io.papermc.paper.datapack.DatapackManager datapackManager;
    private final Server.Spigot spigotServer = new Server.Spigot() {
        private final org.bukkit.configuration.file.YamlConfiguration emptyCfg =
            new org.bukkit.configuration.file.YamlConfiguration();
        @Override public org.bukkit.configuration.file.YamlConfiguration getConfig() { return emptyCfg; }
        @Override public org.bukkit.configuration.file.YamlConfiguration getBukkitConfig() { return emptyCfg; }
        @Override public org.bukkit.configuration.file.YamlConfiguration getSpigotConfig() { return emptyCfg; }
        @Override public org.bukkit.configuration.file.YamlConfiguration getPaperConfig() { return emptyCfg; }
        @Override public void broadcast(net.md_5.bungee.api.chat.BaseComponent component) {
            if (component != null) broadcastMessage(component.toPlainText());
        }
        @Override public void broadcast(net.md_5.bungee.api.chat.BaseComponent... components) {
            if (components != null) broadcastMessage(net.md_5.bungee.api.chat.TextComponent.toPlainText(components));
        }
        @Override public void restart() {
            rine.api.Log.info("Server.Spigot.restart() requested");
        }
    };

    private final Map<String, RinePlayer> playersByName = new ConcurrentHashMap<>();
    private final Map<UUID, RinePlayer> playersByUuid = new ConcurrentHashMap<>();
    private final Map<UUID, OfflinePlayer> offlineByUuid = new ConcurrentHashMap<>();
    private final Map<NamespacedKey, KeyedBossBar> keyedBossBars = new ConcurrentHashMap<>();
    private final Map<String, RineWorld> worldsByName = new ConcurrentHashMap<>();
    private final Map<UUID, RineWorld> worldsByUuid = new ConcurrentHashMap<>();

    private RineServer() {
        this.primaryThread = Thread.currentThread();
        this.nmsServer = new DedicatedServer(this);
        Server proxy = Proxies.implement(Server.class, this);
        this.bukkitServer = new CraftServer(proxy, this, nmsServer);
        this.datapackManager = Proxies.implement(io.papermc.paper.datapack.DatapackManager.class, new Object() {
            public void refreshPacks() {}
            public io.papermc.paper.datapack.Datapack getPack(String name) { return null; }
            public Collection<io.papermc.paper.datapack.Datapack> getPacks() { return Collections.emptyList(); }
            public Collection<io.papermc.paper.datapack.Datapack> getEnabledPacks() { return Collections.emptyList(); }
        });
        this.commandMap = new SimpleCommandMap(bukkitServer, new java.util.HashMap<>());
        this.consoleSender = Proxies.implement(ConsoleCommandSender.class, new Object() {
            private final CommandSender.Spigot consoleSpigot = new CommandSender.Spigot() {
                @Override public void sendMessage(net.md_5.bungee.api.chat.BaseComponent component) {
                    if (component != null) rine.api.Log.info(component.toPlainText());
                }
                @Override public void sendMessage(net.md_5.bungee.api.chat.BaseComponent... components) {
                    if (components != null) rine.api.Log.info(net.md_5.bungee.api.chat.TextComponent.toPlainText(components));
                }
                @Override public void sendMessage(UUID sender, net.md_5.bungee.api.chat.BaseComponent component) {
                    sendMessage(component);
                }
                @Override public void sendMessage(UUID sender, net.md_5.bungee.api.chat.BaseComponent... components) {
                    sendMessage(components);
                }
            };
            public String getName() { return "CONSOLE"; }
            public Component name() { return Component.text("CONSOLE"); }
            public boolean isOp() { return true; }
            public boolean hasPermission(String p) { return true; }
            public boolean hasPermission(org.bukkit.permissions.Permission p) { return true; }
            public boolean isPermissionSet(String p) { return true; }
            public boolean isPermissionSet(org.bukkit.permissions.Permission p) { return true; }
            public void sendMessage(String msg) { if (msg != null) rine.api.Log.info(msg); }
            public void sendMessage(String... msgs) { if (msgs != null) for (String m : msgs) sendMessage(m); }
            public void sendMessage(Component msg) { if (msg != null) rine.api.Log.info(RineJson.componentToPlain(msg)); }
            public void sendPlainMessage(String message) { if (message != null) rine.api.Log.info(message); }
            public CommandSender.Spigot spigot() { return consoleSpigot; }
            public Server getServer() { return bukkitServer; }
        });
        this.itemFactory = Proxies.implement(ItemFactory.class, new Object() {
            public ItemMeta getItemMeta(Material material) {
                Class<? extends ItemMeta> iface = SimpleItemMeta.metaInterfaceFor(material);
                SimpleItemMeta delegate = new SimpleItemMeta(iface);
                return delegate.asBukkit();
            }
            public boolean isApplicable(ItemMeta meta, ItemStack stack) { return meta != null && stack != null; }
            public boolean isApplicable(ItemMeta meta, Material material) { return meta != null && material != null; }
            public boolean equals(ItemMeta m1, ItemMeta m2) {
                if (m1 == m2) return true;
                SimpleItemMeta s1 = SimpleItemMeta.unwrap(m1);
                SimpleItemMeta s2 = SimpleItemMeta.unwrap(m2);
                if (s1 == null && s2 == null) return java.util.Objects.equals(m1, m2);
                if (s1 == null) return s2.isEffectivelyEmpty();
                if (s2 == null) return s1.isEffectivelyEmpty();
                return s1.contentEquals(s2);
            }
            public ItemMeta asMetaFor(ItemMeta meta, ItemStack stack) { return meta != null ? meta.clone() : null; }
            public ItemMeta asMetaFor(ItemMeta meta, Material material) { return meta != null ? meta.clone() : null; }
            public org.bukkit.Color getDefaultLeatherColor() { return org.bukkit.Color.fromRGB(0xA06540); }
            public Component displayName(ItemStack stack) {
                return stack == null ? Component.empty() : stack.effectiveName();
            }
            public ItemStack ensureServerConversions(ItemStack item) { return item; }
        });
        this.unsafeValues = Proxies.implement(UnsafeValues.class, new Object() {
            public Material toLegacy(Material material) { return material != null ? material : Material.AIR; }
            public Material fromLegacy(Material material) { return material != null ? material : Material.AIR; }
            public Material fromLegacy(org.bukkit.material.MaterialData material) {
                return material != null && material.getItemType() != null ? material.getItemType() : Material.AIR;
            }
            public Material fromLegacy(org.bukkit.material.MaterialData material, boolean itemPriority) {
                return fromLegacy(material);
            }
            public BlockData fromLegacy(Material material, byte data) {
                return RineBlockData.of(material != null ? material : Material.AIR);
            }
            public int getDataVersion() { return 5023; }
            public int getProtocolVersion() { return 777; }
            public String getMainLevelName() { return "world"; }
            public boolean isSupportedApiVersion(String apiVersion) { return true; }
            public void checkSupported(org.bukkit.plugin.PluginDescriptionFile pdf) {}
            public byte[] processClass(org.bukkit.plugin.PluginDescriptionFile pdf, String path, byte[] clazz) { return clazz; }
            public Material getMaterial(String material, int version) {
                Material m = Material.matchMaterial(material);
                return m != null ? m : Material.AIR;
            }
            public ItemStack modifyItemStack(ItemStack stack, String arguments) { return stack; }
            public String get(Class<?> aClass, String value) { return value != null ? value.toLowerCase() : ""; }
            public <B extends org.bukkit.Keyed> B get(io.papermc.paper.registry.RegistryKey<B> registry, NamespacedKey key) {
                org.bukkit.Registry<B> reg = io.papermc.paper.registry.RegistryAccess.registryAccess().getRegistry(registry);
                return reg != null ? reg.get(key) : null;
            }
            public com.google.gson.JsonObject serializeItemAsJson(ItemStack itemStack) {
                com.google.gson.JsonObject obj = new com.google.gson.JsonObject();
                if (itemStack == null || itemStack.isEmpty()) {
                    obj.addProperty("id", "minecraft:air");
                    obj.addProperty("count", 0);
                    return obj;
                }
                obj.addProperty("id", "minecraft:" + itemStack.getType().name().toLowerCase());
                obj.addProperty("count", itemStack.getAmount());
                if (itemStack.hasItemMeta()) {
                    String snbt = SimpleItemMeta.toComponentsSnbt(itemStack.getItemMeta());
                    if (snbt != null) obj.addProperty("components", snbt);
                }
                return obj;
            }
            public ItemStack deserializeItemFromJson(com.google.gson.JsonObject data) {
                if (data == null || !data.has("id") || !data.get("id").isJsonPrimitive()) return ItemStack.empty();
                Material m = RineWorld.materialFromState(data.get("id").getAsString());
                if (m == null || m.isAir() || !m.isItem()) return ItemStack.empty();
                int count = data.has("count") && data.get("count").isJsonPrimitive()
                    ? data.get("count").getAsInt() : 1;
                if (count <= 0) return ItemStack.empty();
                ItemStack stack = new ItemStack(m, count);
                if (data.has("components") && data.get("components").isJsonPrimitive()) {
                    String snbt = data.get("components").getAsString();
                    if (snbt != null && !snbt.isEmpty()) {
                        stack.setItemMeta(SimpleItemMeta.fromComponentsSnbt(m, snbt).asBukkit());
                    }
                }
                return stack;
            }
            public ItemStack deserializeStack(Map<String, Object> args) {
                return ItemStack.deserialize(args);
            }
        });

        registerWorld("world", "minecraft:overworld");
        registerWorld("world_nether", "minecraft:the_nether");
        registerWorld("world_the_end", "minecraft:the_end");
    }

    public static synchronized RineServer initIfNeeded() {
        if (INSTANCE == null) {
            INSTANCE = new RineServer();
            if (Bukkit.getServer() == null) {
                Bukkit.setServer(INSTANCE.bukkitServer);
            }
        }
        return INSTANCE;
    }

    public static RineServer get() {
        return initIfNeeded();
    }

    public com.destroystokyo.paper.entity.ai.MobGoals getMobGoals() { return mobGoals; }

    public Server asBukkit() { return bukkitServer; }
    public DedicatedServer nmsServer() { return nmsServer; }
    public RineScheduler schedulerImpl() { return scheduler; }
    public RinePaperSchedulers paperSchedulersImpl() { return paperSchedulers; }
    public SimpleCommandMap commandMapImpl() { return commandMap; }
    public RinePluginManager pluginManagerImpl() { return pluginManager; }
    public RineMessenger messengerImpl() { return messenger; }

    private void refreshServerInfoIfStale() {
        long now = System.currentTimeMillis();
        if (now - lastStatsMs < 1000L || !NativeBridge.isNativeReady()) return;
        lastStatsMs = now;
        try {
            com.google.gson.JsonObject res = RineJson.parseObject(NativeBridge.querySync("{\"query\":\"server_info\"}"));
            if (res.has("tps")) cachedTps = res.get("tps").getAsDouble();
            if (res.has("mspt")) cachedMspt = res.get("mspt").getAsDouble();
            if (res.has("online_mode")) cachedOnlineMode = res.get("online_mode").getAsBoolean();
            if (res.has("port")) cachedPort = res.get("port").getAsInt();
            if (res.has("max_players")) cachedMaxPlayers = res.get("max_players").getAsInt();
            if (res.has("motd")) cachedMotd = res.get("motd").getAsString();
        } catch (Throwable ignored) {}
    }

    public RineWorld registerWorld(String name, String dimKey) {
        RineWorld w = new RineWorld(name, dimKey);
        worldsByName.put(name.toLowerCase(), w);
        worldsByName.put(dimKey.toLowerCase(), w);
        worldsByUuid.put(w.getUID(), w);
        return w;
    }

    public RineWorld worldForDim(String dimKey) {
        if (dimKey == null || dimKey.isEmpty()) return worldsByName.get("world");
        RineWorld w = worldsByName.get(dimKey.toLowerCase());
        if (w != null) return w;
        return registerWorld(dimKey, dimKey);
    }

    public RinePlayer trackJoin(String name, String uuid) {
        return trackJoin(name, uuid, null);
    }

    public RinePlayer trackJoin(String name, String uuid, InetSocketAddress addr) {
        String key = name.toLowerCase();
        RinePlayer existing = playersByName.get(key);
        if (existing != null) {
            if (uuid == null || uuid.isEmpty() || existing.getUniqueId().toString().equalsIgnoreCase(uuid)) {
                existing.setOnline(true);
                if (addr != null) {
                    existing.setAddress(addr);
                }
                playersByUuid.put(existing.getUniqueId(), existing);
                return existing;
            }
            existing.clearActiveInventoryView();
            playersByUuid.remove(existing.getUniqueId());
            nmsServer.getPlayerList().removePlayer(existing.nmsHandle());
            existing.nmsHandle().disconnect();
        }
        RinePlayer p = new RinePlayer(name, uuid, worldsByName.get("world"), nmsServer, addr);
        playersByName.put(key, p);
        playersByUuid.put(p.getUniqueId(), p);
        if (offlineByUuid.size() >= 4096) {
            offlineByUuid.clear();
        }
        offlineByUuid.put(p.getUniqueId(), createOfflinePlayer(p.getUniqueId(), name));
        nmsServer.getPlayerList().addPlayer(p.nmsHandle());
        return p;
    }

    public RinePlayer getOrCreatePlayer(String name) {
        RinePlayer p = playersByName.get(name.toLowerCase());
        return p != null ? p : trackJoin(name, "");
    }

    public RinePlayer getOnlinePlayerImpl(String name) {
        return name == null ? null : playersByName.get(name.toLowerCase());
    }

    public RinePlayer findOnlinePlayerByEid(int eid) {
        if (eid <= 0) return null;
        for (RinePlayer p : playersByName.values()) {
            if (p.peekEntityId() == eid) return p;
        }
        for (RinePlayer p : playersByName.values()) {
            if (!p.isEidSynced()) {
                p.getEntityId();
                if (p.peekEntityId() == eid) return p;
            }
        }
        return null;
    }

    public int onlinePlayerCount() {
        return playersByName.size();
    }

    public RinePlayer firstOnlinePlayer() {
        var it = playersByName.values().iterator();
        return it.hasNext() ? it.next() : null;
    }

    public RinePlayer trackQuit(String name) {
        RinePlayer p = playersByName.remove(name.toLowerCase());
        if (p != null) {
            p.setOnline(false);
            p.clearActiveInventoryView();
            p.clearHiddenEntities();
            playersByUuid.remove(p.getUniqueId());
            nmsServer.getPlayerList().removePlayer(p.nmsHandle());
            p.nmsHandle().disconnect();
        }
        return p;
    }

    public void clearPluginState() {
        for (KeyedBossBar bar : keyedBossBars.values()) {
            try {
                bar.removeAll();
            } catch (Throwable ignored) {}
        }
        keyedBossBars.clear();
        for (RinePlayer p : playersByName.values()) {
            p.clearActiveInventoryView();
            p.clearPluginData();
        }
        nmsServer.clearPluginState();
        rine.paper.spi.RineLog4jProvider.clearFiltersAll();
    }

    // ---- org.bukkit.Server methods ----
    public String getName() { return "Rine"; }
    public String getVersion() { return "git-Rine-26.3 (MC: 26.3)"; }
    public String getBukkitVersion() { return "26.3-R0.1-SNAPSHOT"; }
    public String getMinecraftVersion() { return "26.3"; }
    public Logger getLogger() { return logger; }
    public PluginManager getPluginManager() { return pluginManager.asBukkit(); }
    public Messenger getMessenger() { return messenger.asBukkit(); }
    public ServicesManager getServicesManager() { return servicesManager; }
    public SimpleCommandMap getCommandMap() { return commandMap; }
    public BukkitScheduler getScheduler() { return scheduler.asBukkit(); }
    public io.papermc.paper.threadedregions.scheduler.GlobalRegionScheduler getGlobalRegionScheduler() { return paperSchedulers.globalRegionScheduler(); }
    public io.papermc.paper.threadedregions.scheduler.RegionScheduler getRegionScheduler() { return paperSchedulers.regionScheduler(); }
    public io.papermc.paper.threadedregions.scheduler.AsyncScheduler getAsyncScheduler() { return paperSchedulers.asyncScheduler(); }
    public boolean isOwnedByCurrentRegion(org.bukkit.Location loc) { return isPrimaryThread(); }
    public boolean isOwnedByCurrentRegion(org.bukkit.Location loc, int squareRadiusChunks) { return isPrimaryThread(); }
    public boolean isOwnedByCurrentRegion(org.bukkit.World world, int chunkX, int chunkZ) { return isPrimaryThread(); }
    public boolean isOwnedByCurrentRegion(org.bukkit.World world, int chunkX, int chunkZ, int squareRadiusChunks) { return isPrimaryThread(); }
    public boolean isOwnedByCurrentRegion(org.bukkit.entity.Entity entity) { return isPrimaryThread(); }
    public boolean isGlobalTickThread() { return isPrimaryThread(); }
    public io.papermc.paper.datapack.DatapackManager getDatapackManager() { return datapackManager; }
    public void shutdown() {
        NativeBridge.pushAction(RineJson.action("run_console_command", "line", "stop"));
    }
    public Server.Spigot spigot() { return spigotServer; }
    public ConsoleCommandSender getConsoleSender() { return consoleSender; }
    public ItemFactory getItemFactory() { return itemFactory; }
    public UnsafeValues getUnsafe() { return unsafeValues; }
    public boolean isPrimaryThread() { return Thread.currentThread() == primaryThread; }
    public double[] getTPS() {
        refreshServerInfoIfStale();
        double t = cachedTps > 0.0 ? cachedTps : 20.0;
        return new double[]{t, t, t};
    }
    public double getAverageTickTime() {
        refreshServerInfoIfStale();
        return cachedMspt;
    }
    public boolean getOnlineMode() { refreshServerInfoIfStale(); return cachedOnlineMode; }
    public int getPort() { refreshServerInfoIfStale(); return cachedPort; }
    public String getIp() { return ""; }
    public int getMaxPlayers() { refreshServerInfoIfStale(); return cachedMaxPlayers; }
    public String getMotd() { refreshServerInfoIfStale(); return cachedMotd; }
    public Component motd() { return Component.text(getMotd()); }
    public java.util.Set<OfflinePlayer> getOperators() {
        java.util.Set<OfflinePlayer> ops = new java.util.LinkedHashSet<>();
        for (RinePlayer p : playersByName.values()) {
            if (p.isOp()) ops.add(p.asBukkit());
        }
        return ops;
    }
    public java.util.Set<OfflinePlayer> getWhitelistedPlayers() { return java.util.Collections.emptySet(); }
    public boolean hasWhitelist() { return false; }
    public File getPluginsFolder() { return new File("plugins"); }
    public File getWorldContainer() { return new File("."); }

    public Collection<? extends Player> getOnlinePlayers() {
        List<Player> out = new ArrayList<>(playersByName.size());
        for (RinePlayer p : playersByName.values()) out.add(p.asBukkit());
        return Collections.unmodifiableList(out);
    }

    public Player getPlayer(String name) {
        if (name == null) return null;
        RinePlayer p = playersByName.get(name.toLowerCase());
        return p != null ? p.asBukkit() : null;
    }

    public Player getPlayerExact(String name) { return getPlayer(name); }
    public Player getPlayer(UUID id) {
        RinePlayer p = playersByUuid.get(id);
        return p != null ? p.asBukkit() : null;
    }

    public OfflinePlayer getOfflinePlayer(UUID id) {
        if (id == null) return null;
        RinePlayer online = playersByUuid.get(id);
        if (online != null) return online.asBukkit();
        OfflinePlayer cached = offlineByUuid.get(id);
        if (cached != null) return cached;
        return createOfflinePlayer(id, null, false);
    }

    public OfflinePlayer getOfflinePlayer(String name) {
        if (name == null) return null;
        RinePlayer online = playersByName.get(name.toLowerCase());
        if (online != null) return online.asBukkit();
        UUID uid = UUID.nameUUIDFromBytes(("OfflinePlayer:" + name).getBytes(StandardCharsets.UTF_8));
        OfflinePlayer cached = offlineByUuid.get(uid);
        return cached != null ? cached : createOfflinePlayer(uid, name, false);
    }

    public OfflinePlayer[] getOfflinePlayers() {
        List<OfflinePlayer> list = new ArrayList<>();
        for (RinePlayer p : playersByName.values()) list.add(p.asBukkit());
        for (Map.Entry<UUID, OfflinePlayer> e : offlineByUuid.entrySet()) {
            if (!playersByUuid.containsKey(e.getKey())) list.add(e.getValue());
        }
        return list.toArray(new OfflinePlayer[0]);
    }

    private OfflinePlayer createOfflinePlayer(UUID uid, String name) {
        return createOfflinePlayer(uid, name, true);
    }

    private OfflinePlayer createOfflinePlayer(UUID uid, String name, boolean playedBefore) {
        return Proxies.implement(OfflinePlayer.class, new Object() {
            private boolean op = false;
            public boolean isOnline() { return playersByUuid.containsKey(uid); }
            public String getName() {
                RinePlayer on = playersByUuid.get(uid);
                return on != null ? on.getName() : name;
            }
            public UUID getUniqueId() { return uid; }
            public Player getPlayer() { return RineServer.this.getPlayer(uid); }
            public boolean isOp() { return op; }
            public void setOp(boolean v) { op = v; }
            public boolean hasPlayedBefore() { return playedBefore || playersByUuid.containsKey(uid); }
            public boolean isBanned() { return false; }
            public boolean isWhitelisted() { return true; }
        });
    }

    public BlockData createBlockData(Material material) {
        return RineBlockData.of(material);
    }

    public BlockData createBlockData(Material material, Consumer<? super BlockData> consumer) {
        BlockData bd = RineBlockData.of(material);
        if (consumer != null) consumer.accept(bd);
        return bd;
    }

    public BlockData createBlockData(String data) {
        return RineBlockData.ofSpec(data);
    }

    public BlockData createBlockData(Material material, String data) {
        return RineBlockData.of(material, data);
    }

    public ScoreboardManager getScoreboardManager() {
        return scoreboardManager.asBukkit();
    }

    public BossBar createBossBar(String title, BarColor color, BarStyle style, BarFlag... flags) {
        return new RineBossBar(null, title, color, style, flags).asBukkit();
    }

    public <T extends org.bukkit.Keyed> org.bukkit.Registry<T> getRegistry(Class<T> tClass) {
        return io.papermc.paper.registry.RegistryAccess.registryAccess().getRegistry(tClass);
    }

    public <T extends org.bukkit.Keyed> org.bukkit.Tag<T> getTag(String registry, NamespacedKey tag, Class<T> clazz) {
        return rine.paper.spi.RineRegistryElements.getTag(registry, tag, clazz);
    }

    public <T extends org.bukkit.Keyed> Iterable<org.bukkit.Tag<T>> getTags(String registry, Class<T> clazz) {
        return rine.paper.spi.RineRegistryElements.getTags(registry, clazz);
    }

    public KeyedBossBar createBossBar(NamespacedKey key, String title, BarColor color, BarStyle style, BarFlag... flags) {
        RineBossBar bar = new RineBossBar(key, title, color, style, flags);
        KeyedBossBar keyed = bar.asBukkit();
        if (key != null) keyedBossBars.put(key, keyed);
        return keyed;
    }

    public KeyedBossBar getBossBar(NamespacedKey key) {
        return key == null ? null : keyedBossBars.get(key);
    }

    public boolean removeBossBar(NamespacedKey key) {
        return key != null && keyedBossBars.remove(key) != null;
    }

    public com.destroystokyo.paper.profile.PlayerProfile createProfile(UUID id) {
        return createProfile(id, null);
    }

    public com.destroystokyo.paper.profile.PlayerProfile createProfile(String name) {
        return createProfile(null, name);
    }

    public com.destroystokyo.paper.profile.PlayerProfile createProfile(UUID id, String name) {
        return createProfileExact(id, name);
    }

    public com.destroystokyo.paper.profile.PlayerProfile createProfileExact(UUID id, String name) {
        return Proxies.implement(com.destroystokyo.paper.profile.PlayerProfile.class, new Object() {
            private UUID uid = id;
            private String pname = name;
            private final java.util.Set<com.destroystokyo.paper.profile.ProfileProperty> props = new java.util.LinkedHashSet<>();
            public String getName() { return pname; }
            public String setName(String n) { String old = pname; pname = n; return old; }
            public UUID getId() { return uid; }
            public UUID setId(UUID u) { UUID old = uid; uid = u; return old; }
            public UUID getUniqueId() { return uid; }
            public java.util.Set<com.destroystokyo.paper.profile.ProfileProperty> getProperties() { return props; }
            public boolean hasProperty(String prop) { return props.stream().anyMatch(p -> p.getName().equals(prop)); }
            public void setProperty(com.destroystokyo.paper.profile.ProfileProperty prop) { if (prop != null) props.add(prop); }
            public boolean isComplete() { return uid != null && pname != null; }
            public boolean complete() { return isComplete(); }
            public boolean complete(boolean textures) { return isComplete(); }
            public boolean completeFromCache() { return isComplete(); }
            public boolean completeFromCache(boolean onlineMode) { return isComplete(); }
            public boolean completeFromCache(boolean lookupUUID, boolean onlineMode) { return isComplete(); }
        });
    }

    public List<World> getWorlds() {
        List<World> out = new ArrayList<>(worldsByUuid.size());
        for (RineWorld w : worldsByUuid.values()) out.add(w.asBukkit());
        return out;
    }

    public World getWorld(String name) {
        if (name == null) return null;
        RineWorld w = worldsByName.get(name.toLowerCase());
        return w != null ? w.asBukkit() : null;
    }

    public World getWorld(UUID uid) {
        RineWorld w = worldsByUuid.get(uid);
        return w != null ? w.asBukkit() : null;
    }

    public PluginCommand getPluginCommand(String name) {
        org.bukkit.command.Command cmd = commandMap.getCommand(name);
        return cmd instanceof PluginCommand pc ? pc : null;
    }

    public int broadcastMessage(String message) {
        if (message != null) {
            NativeBridge.pushAction(rine.api.Wire.pack("broadcast", message));
        }
        return playersByName.size();
    }

    public int broadcast(Component message) {
        if (message != null) {
            NativeBridge.pushAction(RineJson.action("broadcast_component", "text_json", RineJson.componentToJson(message)));
        }
        return playersByName.size();
    }

    public boolean dispatchCommand(CommandSender sender, String commandLine) {
        if (commandLine == null || commandLine.isBlank()) return false;
        String bare = commandLine.startsWith("/") ? commandLine.substring(1).trim() : commandLine.trim();
        if (commandMap.dispatch(sender, bare)) {
            return true;
        }
        if (sender instanceof Player p) {
            NativeBridge.pushAction(RineJson.action("run_command", "player", p.getName(), "line", "/" + bare));
        } else {
            NativeBridge.pushAction(RineJson.action("run_console_command", "line", bare));
        }
        return true;
    }

    public Inventory createInventory(InventoryHolder owner, int size) {
        return createInventory(owner, size, org.bukkit.event.inventory.InventoryType.CHEST.defaultTitle());
    }

    public Inventory createInventory(InventoryHolder owner, int size, String title) {
        return createInventory(owner, size, title != null ? Component.text(title) : org.bukkit.event.inventory.InventoryType.CHEST.defaultTitle());
    }

    public Inventory createInventory(InventoryHolder owner, int size, Component title) {
        int clamped = Math.max(9, Math.min(54, ((size + 8) / 9) * 9));
        return new RineInventory(owner, org.bukkit.event.inventory.InventoryType.CHEST, clamped, title).asBukkit();
    }

    public Inventory createInventory(InventoryHolder owner, org.bukkit.event.inventory.InventoryType type) {
        org.bukkit.event.inventory.InventoryType t = type != null ? type : org.bukkit.event.inventory.InventoryType.CHEST;
        return createInventory(owner, t, t.defaultTitle());
    }

    public Inventory createInventory(InventoryHolder owner, org.bukkit.event.inventory.InventoryType type, String title) {
        org.bukkit.event.inventory.InventoryType t = type != null ? type : org.bukkit.event.inventory.InventoryType.CHEST;
        return createInventory(owner, t, title != null ? Component.text(title) : t.defaultTitle());
    }

    public Inventory createInventory(InventoryHolder owner, org.bukkit.event.inventory.InventoryType type, Component title) {
        org.bukkit.event.inventory.InventoryType t = type != null ? type : org.bukkit.event.inventory.InventoryType.CHEST;
        return new RineInventory(owner, t, Math.max(1, t.getDefaultSize()), title).asBukkit();
    }

    public static final class SimpleItemMeta implements RineItemMetaProxy {
        private static final Object CONTENT_EQUALS_TIE_LOCK = new Object();
        private final Class<? extends ItemMeta> metaClass;
        private ItemMeta bukkitProxy;
        private String displayName;
        private Component adventureName;
        private String itemName;
        private Component adventureItemName;
        private String localizedName;
        private final List<Component> adventureLore = new ArrayList<>();
        private Integer customModelData;
        private boolean unbreakable;
        private int damage = 0;
        private Integer maxDamage;
        private final Map<Enchantment, Integer> enchants = new java.util.LinkedHashMap<>();
        private final Map<Enchantment, Integer> storedEnchants = new java.util.LinkedHashMap<>();
        private final java.util.Set<ItemFlag> itemFlags = new java.util.LinkedHashSet<>();
        private final RinePersistentDataContainer pdc = new RinePersistentDataContainer();
        private OfflinePlayer owningPlayer;
        private com.destroystokyo.paper.profile.PlayerProfile playerProfile;
        private org.bukkit.potion.PotionType basePotionType;
        private final List<org.bukkit.potion.PotionEffect> customEffects = new ArrayList<>();
        private org.bukkit.Color color;
        private String bookTitle;
        private Component adventureBookTitle;
        private String bookAuthor;
        private Component adventureBookAuthor;
        private final List<Component> bookPages = new ArrayList<>();
        private BookMeta.Generation bookGeneration;
        private ArmorTrim trim;

        public SimpleItemMeta() {
            this(ItemMeta.class);
        }

        public SimpleItemMeta(Class<? extends ItemMeta> metaClass) {
            this.metaClass = metaClass != null ? metaClass : ItemMeta.class;
        }

        @Override
        public SimpleItemMeta rineItemMetaDelegate() {
            return this;
        }

        public static Class<? extends ItemMeta> metaInterfaceFor(Material material) {
            if (material == null) return org.bukkit.inventory.meta.Damageable.class;
            String mn = material.name();
            if (mn.equals("PLAYER_HEAD") || mn.equals("PLAYER_WALL_HEAD")) return SkullMeta.class;
            if (mn.equals("POTION") || mn.equals("SPLASH_POTION") || mn.equals("LINGERING_POTION") || mn.equals("TIPPED_ARROW")) return PotionMeta.class;
            if (mn.equals("WRITABLE_BOOK") || mn.equals("WRITTEN_BOOK")) return BookMeta.class;
            if (mn.equals("ENCHANTED_BOOK")) return EnchantmentStorageMeta.class;
            if (mn.equals("FILLED_MAP")) return MapMeta.class;
            if (mn.equals("CROSSBOW")) return CrossbowMeta.class;
            if (mn.equals("FIREWORK_ROCKET")) return FireworkMeta.class;
            if (mn.equals("SHIELD")) return ShieldMeta.class;
            if (mn.endsWith("_BANNER")) return BannerMeta.class;
            if (mn.endsWith("_SPAWN_EGG")) return SpawnEggMeta.class;
            if (mn.equals("COMPASS")) return CompassMeta.class;
            if (mn.endsWith("BUNDLE")) return BundleMeta.class;
            if (mn.equals("KNOWLEDGE_BOOK")) return KnowledgeBookMeta.class;
            if (mn.equals("GOAT_HORN")) return MusicInstrumentMeta.class;
            if (mn.equals("OMINOUS_BOTTLE")) return OminousBottleMeta.class;
            if (mn.equals("WOLF_ARMOR") || mn.equals("LEATHER_HELMET") || mn.equals("LEATHER_CHESTPLATE")
                || mn.equals("LEATHER_LEGGINGS") || mn.equals("LEATHER_BOOTS")) {
                return ColorableArmorMeta.class;
            }
            if (mn.startsWith("LEATHER_")) return LeatherArmorMeta.class;
            if (mn.endsWith("_HELMET") || mn.endsWith("_CHESTPLATE") || mn.endsWith("_LEGGINGS") || mn.endsWith("_BOOTS")) {
                return ArmorMeta.class;
            }
            if (mn.endsWith("SHULKER_BOX") || mn.equals("CHEST") || mn.equals("TRAPPED_CHEST")
                || mn.equals("ENDER_CHEST") || mn.equals("COPPER_CHEST") || mn.endsWith("_COPPER_CHEST")
                || mn.equals("BARREL") || mn.equals("FURNACE") || mn.equals("BLAST_FURNACE")
                || mn.equals("SMOKER") || mn.equals("DISPENSER") || mn.equals("DROPPER")
                || mn.equals("HOPPER") || mn.equals("SPAWNER") || mn.equals("BEACON")
                || mn.endsWith("_SIGN") || mn.equals("DECORATED_POT") || mn.equals("CHISELED_BOOKSHELF")
                || mn.equals("LECTERN") || mn.equals("CAMPFIRE") || mn.equals("SOUL_CAMPFIRE")
                || mn.equals("BEEHIVE") || mn.equals("BEE_NEST") || mn.equals("SUSPICIOUS_SAND")
                || mn.equals("SUSPICIOUS_GRAVEL") || mn.equals("CREAKING_HEART")
                || mn.equals("VAULT") || mn.equals("TRIAL_SPAWNER")) {
                return BlockStateMeta.class;
            }
            return org.bukkit.inventory.meta.Damageable.class;
        }

        public static SimpleItemMeta unwrap(ItemMeta meta) {
            return (meta instanceof RineItemMetaProxy p) ? p.rineItemMetaDelegate() : null;
        }

        interface DmgSkullMeta extends SkullMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgSkullMeta clone(); }
        interface DmgPotionMeta extends PotionMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgPotionMeta clone(); }
        interface DmgBookMeta extends BookMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgBookMeta clone(); }
        interface DmgEnchantmentStorageMeta extends EnchantmentStorageMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgEnchantmentStorageMeta clone(); }
        interface DmgMapMeta extends MapMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgMapMeta clone(); }
        interface DmgCrossbowMeta extends CrossbowMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgCrossbowMeta clone(); }
        interface DmgFireworkMeta extends FireworkMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgFireworkMeta clone(); }
        interface DmgShieldMeta extends ShieldMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgShieldMeta clone(); }
        interface DmgBannerMeta extends BannerMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgBannerMeta clone(); }
        interface DmgSpawnEggMeta extends SpawnEggMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgSpawnEggMeta clone(); }
        interface DmgCompassMeta extends CompassMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgCompassMeta clone(); }
        interface DmgBundleMeta extends BundleMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgBundleMeta clone(); }
        interface DmgKnowledgeBookMeta extends KnowledgeBookMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgKnowledgeBookMeta clone(); }
        interface DmgMusicInstrumentMeta extends MusicInstrumentMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgMusicInstrumentMeta clone(); }
        interface DmgOminousBottleMeta extends OminousBottleMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgOminousBottleMeta clone(); }
        interface DmgColorableArmorMeta extends ColorableArmorMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgColorableArmorMeta clone(); }
        interface DmgLeatherArmorMeta extends LeatherArmorMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgLeatherArmorMeta clone(); }
        interface DmgArmorMeta extends ArmorMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgArmorMeta clone(); }
        interface DmgBlockStateMeta extends BlockStateMeta, org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgBlockStateMeta clone(); }
        interface DmgItemMeta extends org.bukkit.inventory.meta.Damageable, RineItemMetaProxy { @Override DmgItemMeta clone(); }

        private static Class<? extends ItemMeta> proxyInterfaceFor(Class<? extends ItemMeta> mc) {
            if (mc == SkullMeta.class) return DmgSkullMeta.class;
            if (mc == PotionMeta.class) return DmgPotionMeta.class;
            if (mc == BookMeta.class) return DmgBookMeta.class;
            if (mc == EnchantmentStorageMeta.class) return DmgEnchantmentStorageMeta.class;
            if (mc == MapMeta.class) return DmgMapMeta.class;
            if (mc == CrossbowMeta.class) return DmgCrossbowMeta.class;
            if (mc == FireworkMeta.class) return DmgFireworkMeta.class;
            if (mc == ShieldMeta.class) return DmgShieldMeta.class;
            if (mc == BannerMeta.class) return DmgBannerMeta.class;
            if (mc == SpawnEggMeta.class) return DmgSpawnEggMeta.class;
            if (mc == CompassMeta.class) return DmgCompassMeta.class;
            if (mc == BundleMeta.class) return DmgBundleMeta.class;
            if (mc == KnowledgeBookMeta.class) return DmgKnowledgeBookMeta.class;
            if (mc == MusicInstrumentMeta.class) return DmgMusicInstrumentMeta.class;
            if (mc == OminousBottleMeta.class) return DmgOminousBottleMeta.class;
            if (mc == ColorableArmorMeta.class) return DmgColorableArmorMeta.class;
            if (mc == LeatherArmorMeta.class) return DmgLeatherArmorMeta.class;
            if (mc == ArmorMeta.class) return DmgArmorMeta.class;
            if (mc == BlockStateMeta.class) return DmgBlockStateMeta.class;
            return DmgItemMeta.class;
        }

        public synchronized ItemMeta asBukkit() {
            if (bukkitProxy == null) {
                Class<? extends ItemMeta> pIface = proxyInterfaceFor(metaClass);
                bukkitProxy = Proxies.implement(pIface, this, RineItemMetaProxy.class);
            }
            return bukkitProxy;
        }

        public synchronized boolean isEffectivelyEmpty() {
            return displayName == null && adventureName == null
                && itemName == null && adventureItemName == null
                && localizedName == null
                && adventureLore.isEmpty()
                && customModelData == null && !unbreakable
                && damage == 0 && maxDamage == null
                && enchants.isEmpty() && storedEnchants.isEmpty() && itemFlags.isEmpty()
                && pdc.isEmpty()
                && owningPlayer == null && playerProfile == null
                && basePotionType == null && customEffects.isEmpty() && color == null
                && bookTitle == null && adventureBookTitle == null
                && bookAuthor == null && adventureBookAuthor == null
                && bookPages.isEmpty() && bookGeneration == null
                && trim == null;
        }

        public boolean contentEquals(SimpleItemMeta o) {
            if (this == o) return true;
            if (o == null) return false;
            int h1 = System.identityHashCode(this);
            int h2 = System.identityHashCode(o);
            if (h1 < h2) {
                synchronized (this) {
                    synchronized (o) {
                        return contentEqualsLocked(o);
                    }
                }
            } else if (h1 > h2) {
                synchronized (o) {
                    synchronized (this) {
                        return contentEqualsLocked(o);
                    }
                }
            } else {
                synchronized (CONTENT_EQUALS_TIE_LOCK) {
                    synchronized (this) {
                        synchronized (o) {
                            return contentEqualsLocked(o);
                        }
                    }
                }
            }
        }

        private boolean contentEqualsLocked(SimpleItemMeta o) {
            return java.util.Objects.equals(getDisplayName(), o.getDisplayName())
                && java.util.Objects.equals(adventureName, o.adventureName)
                && java.util.Objects.equals(itemName, o.itemName)
                && java.util.Objects.equals(adventureItemName, o.adventureItemName)
                && java.util.Objects.equals(localizedName, o.localizedName)
                && java.util.Objects.equals(adventureLore, o.adventureLore)
                && java.util.Objects.equals(customModelData, o.customModelData)
                && unbreakable == o.unbreakable
                && damage == o.damage
                && java.util.Objects.equals(maxDamage, o.maxDamage)
                && java.util.Objects.equals(enchants, o.enchants)
                && java.util.Objects.equals(storedEnchants, o.storedEnchants)
                && java.util.Objects.equals(itemFlags, o.itemFlags)
                && java.util.Objects.equals(pdc.rawEntries(), o.pdc.rawEntries())
                && java.util.Objects.equals(owningPlayer, o.owningPlayer)
                && java.util.Objects.equals(playerProfile, o.playerProfile)
                && java.util.Objects.equals(basePotionType, o.basePotionType)
                && java.util.Objects.equals(customEffects, o.customEffects)
                && java.util.Objects.equals(color, o.color)
                && java.util.Objects.equals(bookTitle, o.bookTitle)
                && java.util.Objects.equals(adventureBookTitle, o.adventureBookTitle)
                && java.util.Objects.equals(bookAuthor, o.bookAuthor)
                && java.util.Objects.equals(adventureBookAuthor, o.adventureBookAuthor)
                && java.util.Objects.equals(bookPages, o.bookPages)
                && java.util.Objects.equals(bookGeneration, o.bookGeneration)
                && java.util.Objects.equals(trim, o.trim);
        }

        // ---- Display / Custom / Item Name ----
        public synchronized boolean hasCustomName() { return displayName != null || adventureName != null; }
        public synchronized Component customName() { return displayName(); }
        public synchronized void customName(Component name) { displayName(name); }
        public synchronized boolean hasDisplayName() { return displayName != null || adventureName != null; }
        public synchronized String getDisplayName() {
            if (displayName != null) return displayName;
            return adventureName != null ? RineJson.componentToPlain(adventureName) : "";
        }
        public synchronized void setDisplayName(String name) {
            this.displayName = name;
            this.adventureName = name != null ? Component.text(name) : null;
        }
        public synchronized Component displayName() {
            return adventureName != null ? adventureName : (displayName != null ? Component.text(displayName) : null);
        }
        public synchronized void displayName(Component name) {
            this.adventureName = name;
            this.displayName = name != null ? RineJson.componentToPlain(name) : null;
        }
        public synchronized boolean hasItemName() { return itemName != null || adventureItemName != null; }
        public synchronized Component itemName() {
            return adventureItemName != null ? adventureItemName : (itemName != null ? Component.text(itemName) : Component.empty());
        }
        public synchronized void itemName(Component name) {
            this.adventureItemName = name;
            this.itemName = name != null ? RineJson.componentToPlain(name) : null;
        }
        public synchronized String getItemName() {
            if (itemName != null) return itemName;
            return adventureItemName != null ? RineJson.componentToPlain(adventureItemName) : "";
        }
        public synchronized void setItemName(String name) {
            this.itemName = name;
            this.adventureItemName = name != null ? Component.text(name) : null;
        }
        public synchronized boolean hasLocalizedName() { return localizedName != null; }
        public synchronized String getLocalizedName() { return localizedName == null ? "" : localizedName; }
        public synchronized void setLocalizedName(String name) { this.localizedName = name; }

        // ---- Lore (String + Adventure Component) ----
        public synchronized boolean hasLore() { return !adventureLore.isEmpty(); }
        public synchronized List<Component> lore() {
            return adventureLore.isEmpty() ? null : new ArrayList<>(adventureLore);
        }
        public synchronized void lore(List<? extends Component> l) {
            adventureLore.clear();
            if (l != null) {
                for (Component c : l) adventureLore.add(c != null ? c : Component.empty());
            }
        }
        public synchronized List<String> getLore() {
            if (adventureLore.isEmpty()) return null;
            List<String> out = new ArrayList<>(adventureLore.size());
            for (Component c : adventureLore) out.add(RineJson.componentToPlain(c));
            return out;
        }
        public synchronized void setLore(List<String> l) {
            adventureLore.clear();
            if (l != null) {
                for (String s : l) adventureLore.add(Component.text(s == null ? "" : s));
            }
        }

        // ---- CustomModelData / Unbreakable / Damageable ----
        public synchronized boolean hasCustomModelData() { return customModelData != null; }
        public synchronized int getCustomModelData() { return customModelData == null ? 0 : customModelData; }
        public synchronized void setCustomModelData(Integer d) { this.customModelData = d; }
        public synchronized boolean isUnbreakable() { return unbreakable; }
        public synchronized void setUnbreakable(boolean u) { this.unbreakable = u; }

        public synchronized boolean hasDamage() { return damage > 0; }
        public synchronized boolean hasDamageValue() { return damage > 0; }
        public synchronized int getDamage() { return damage; }
        public synchronized void setDamage(int damage) { this.damage = Math.max(0, damage); }
        public synchronized void resetDamage() { this.damage = 0; }
        public synchronized boolean hasMaxDamage() { return maxDamage != null; }
        public synchronized int getMaxDamage() { return maxDamage == null ? 0 : maxDamage; }
        public synchronized void setMaxDamage(Integer maxDamage) { this.maxDamage = maxDamage; }

        // ---- Enchantments & Flags ----
        public synchronized boolean hasEnchants() { return !enchants.isEmpty(); }
        public synchronized boolean hasEnchant(Enchantment ench) { return ench != null && enchants.containsKey(ench); }
        public synchronized int getEnchantLevel(Enchantment ench) { return ench == null ? 0 : enchants.getOrDefault(ench, 0); }
        public synchronized Map<Enchantment, Integer> getEnchants() { return Collections.unmodifiableMap(new java.util.LinkedHashMap<>(enchants)); }
        public synchronized boolean addEnchant(Enchantment ench, int level, boolean ignoreLevelRestriction) {
            if (ench == null) return false;
            enchants.put(ench, level);
            return true;
        }
        public synchronized boolean removeEnchant(Enchantment ench) { return ench != null && enchants.remove(ench) != null; }
        public synchronized void removeEnchantments() { enchants.clear(); }
        public synchronized boolean hasConflictingEnchant(Enchantment ench) { return false; }

        // ---- EnchantmentStorageMeta ----
        public synchronized boolean hasStoredEnchants() { return !storedEnchants.isEmpty(); }
        public synchronized boolean hasStoredEnchant(Enchantment ench) { return ench != null && storedEnchants.containsKey(ench); }
        public synchronized int getStoredEnchantLevel(Enchantment ench) { return ench == null ? 0 : storedEnchants.getOrDefault(ench, 0); }
        public synchronized Map<Enchantment, Integer> getStoredEnchants() {
            return Collections.unmodifiableMap(new java.util.LinkedHashMap<>(storedEnchants));
        }
        public synchronized boolean addStoredEnchant(Enchantment ench, int level, boolean ignoreLevelRestriction) {
            if (ench == null) return false;
            storedEnchants.put(ench, level);
            return true;
        }
        public synchronized boolean removeStoredEnchant(Enchantment ench) {
            return ench != null && storedEnchants.remove(ench) != null;
        }
        public synchronized boolean hasConflictingStoredEnchant(Enchantment ench) { return false; }
        public synchronized void addItemFlags(ItemFlag... flags) { if (flags != null) Collections.addAll(itemFlags, flags); }
        public synchronized void removeItemFlags(ItemFlag... flags) { if (flags != null) for (ItemFlag f : flags) itemFlags.remove(f); }
        public synchronized java.util.Set<ItemFlag> getItemFlags() { return Collections.unmodifiableSet(new java.util.LinkedHashSet<>(itemFlags)); }
        public synchronized boolean hasItemFlag(ItemFlag flag) { return flag != null && itemFlags.contains(flag); }
        public PersistentDataContainer getPersistentDataContainer() { return pdc.asBukkit(); }

        // ---- SkullMeta ----
        public synchronized String getOwner() { return owningPlayer != null ? owningPlayer.getName() : (playerProfile != null ? playerProfile.getName() : null); }
        public synchronized boolean hasOwner() { return owningPlayer != null || playerProfile != null; }
        public synchronized boolean setOwner(String owner) {
            this.owningPlayer = owner != null ? RineServer.get().getOfflinePlayer(owner) : null;
            this.playerProfile = owner != null ? RineServer.get().createProfile(owner) : null;
            return true;
        }
        public synchronized OfflinePlayer getOwningPlayer() { return owningPlayer; }
        public synchronized boolean setOwningPlayer(OfflinePlayer owner) {
            this.owningPlayer = owner;
            if (owner != null) {
                this.playerProfile = RineServer.get().createProfile(owner.getUniqueId(), owner.getName());
            }
            return true;
        }
        public synchronized com.destroystokyo.paper.profile.PlayerProfile getPlayerProfile() { return playerProfile; }
        public synchronized void setPlayerProfile(com.destroystokyo.paper.profile.PlayerProfile profile) { this.playerProfile = profile; }

        // ---- PotionMeta ----
        public synchronized org.bukkit.potion.PotionType getBasePotionType() { return basePotionType; }
        public synchronized void setBasePotionType(org.bukkit.potion.PotionType type) { this.basePotionType = type; }
        public synchronized boolean hasBasePotionType() { return basePotionType != null; }
        public synchronized boolean hasCustomEffects() { return !customEffects.isEmpty(); }
        public synchronized List<org.bukkit.potion.PotionEffect> getCustomEffects() { return Collections.unmodifiableList(new ArrayList<>(customEffects)); }
        public synchronized List<org.bukkit.potion.PotionEffect> getAllEffects() {
            List<org.bukkit.potion.PotionEffect> all = new ArrayList<>();
            if (basePotionType != null && basePotionType.getPotionEffects() != null) {
                all.addAll(basePotionType.getPotionEffects());
            }
            all.addAll(customEffects);
            return all;
        }
        public synchronized boolean addCustomEffect(org.bukkit.potion.PotionEffect effect, boolean overwrite) {
            if (effect == null) return false;
            if (!overwrite && hasCustomEffect(effect.getType())) return false;
            removeCustomEffect(effect.getType());
            customEffects.add(effect);
            return true;
        }
        public synchronized boolean removeCustomEffect(org.bukkit.potion.PotionEffectType type) {
            if (type == null) return false;
            return customEffects.removeIf(e -> type.equals(e.getType()));
        }
        public synchronized boolean hasCustomEffect(org.bukkit.potion.PotionEffectType type) {
            if (type == null) return false;
            for (var e : customEffects) if (type.equals(e.getType())) return true;
            return false;
        }
        public synchronized boolean setMainEffect(org.bukkit.potion.PotionEffectType type) { return true; }
        public synchronized boolean clearCustomEffects() { boolean b = !customEffects.isEmpty(); customEffects.clear(); return b; }
        public synchronized boolean hasColor() { return color != null; }
        public synchronized org.bukkit.Color getColor() { return color; }
        public synchronized void setColor(org.bukkit.Color color) { this.color = color; }
        public synchronized org.bukkit.Color computeEffectiveColor() { return color != null ? color : org.bukkit.Color.fromRGB(0x385DC6); }

        // ---- LeatherArmorMeta / ArmorMeta ----
        public synchronized boolean isDyed() { return color != null; }
        public synchronized boolean hasTrim() { return trim != null; }
        public synchronized ArmorTrim getTrim() { return trim; }
        public synchronized void setTrim(ArmorTrim trim) { this.trim = trim; }

        // ---- BookMeta ----
        public synchronized boolean hasTitle() { return bookTitle != null || adventureBookTitle != null; }
        public synchronized String getTitle() { return bookTitle != null ? bookTitle : (adventureBookTitle != null ? RineJson.componentToPlain(adventureBookTitle) : null); }
        public synchronized boolean setTitle(String title) {
            this.bookTitle = title;
            this.adventureBookTitle = title != null ? Component.text(title) : null;
            return true;
        }
        public synchronized Component title() { return adventureBookTitle != null ? adventureBookTitle : (bookTitle != null ? Component.text(bookTitle) : null); }
        public synchronized BookMeta title(Component title) {
            this.adventureBookTitle = title;
            this.bookTitle = title != null ? RineJson.componentToPlain(title) : null;
            return (BookMeta) asBukkit();
        }
        public synchronized boolean hasAuthor() { return bookAuthor != null || adventureBookAuthor != null; }
        public synchronized String getAuthor() { return bookAuthor != null ? bookAuthor : (adventureBookAuthor != null ? RineJson.componentToPlain(adventureBookAuthor) : null); }
        public synchronized void setAuthor(String author) {
            this.bookAuthor = author;
            this.adventureBookAuthor = author != null ? Component.text(author) : null;
        }
        public synchronized Component author() { return adventureBookAuthor != null ? adventureBookAuthor : (bookAuthor != null ? Component.text(bookAuthor) : null); }
        public synchronized BookMeta author(Component author) {
            this.adventureBookAuthor = author;
            this.bookAuthor = author != null ? RineJson.componentToPlain(author) : null;
            return (BookMeta) asBukkit();
        }
        public synchronized boolean hasGeneration() { return bookGeneration != null; }
        public synchronized BookMeta.Generation getGeneration() { return bookGeneration; }
        public synchronized void setGeneration(BookMeta.Generation generation) { this.bookGeneration = generation; }
        public synchronized int getPageCount() { return bookPages.size(); }
        public synchronized boolean hasPages() { return !bookPages.isEmpty(); }
        public synchronized String getPage(int page) {
            if (page < 1 || page > bookPages.size()) throw new IllegalArgumentException("Invalid page " + page);
            return RineJson.componentToPlain(bookPages.get(page - 1));
        }
        public synchronized void setPage(int page, String data) {
            if (page < 1 || page > bookPages.size()) throw new IllegalArgumentException("Invalid page " + page);
            bookPages.set(page - 1, Component.text(data == null ? "" : data));
        }
        public synchronized List<String> getPages() {
            List<String> out = new ArrayList<>(bookPages.size());
            for (Component c : bookPages) out.add(RineJson.componentToPlain(c));
            return out;
        }
        public synchronized void setPages(List<String> pages) {
            bookPages.clear();
            if (pages != null) for (String s : pages) bookPages.add(Component.text(s == null ? "" : s));
        }
        public synchronized void setPages(String... pages) {
            bookPages.clear();
            if (pages != null) for (String s : pages) bookPages.add(Component.text(s == null ? "" : s));
        }
        public synchronized void addPage(String... pages) {
            if (pages != null) for (String s : pages) bookPages.add(Component.text(s == null ? "" : s));
        }
        public synchronized Component page(int page) {
            if (page < 1 || page > bookPages.size()) throw new IllegalArgumentException("Invalid page " + page);
            return bookPages.get(page - 1);
        }
        public synchronized void page(int page, Component data) {
            if (page < 1 || page > bookPages.size()) throw new IllegalArgumentException("Invalid page " + page);
            bookPages.set(page - 1, data == null ? Component.empty() : data);
        }
        public synchronized void addPages(Component... pages) {
            if (pages != null) for (Component c : pages) bookPages.add(c == null ? Component.empty() : c);
        }
        public synchronized List<Component> pages() { return Collections.unmodifiableList(new ArrayList<>(bookPages)); }
        public synchronized BookMeta pages(List<Component> pages) {
            bookPages.clear();
            if (pages != null) for (Component c : pages) bookPages.add(c == null ? Component.empty() : c);
            return (BookMeta) asBukkit();
        }
        public synchronized BookMeta pages(Component... pages) {
            bookPages.clear();
            if (pages != null) for (Component c : pages) bookPages.add(c == null ? Component.empty() : c);
            return (BookMeta) asBukkit();
        }

        // ---- Serialization / SNBT ----
        public synchronized Map<String, Object> serialize() {
            Map<String, Object> out = new java.util.LinkedHashMap<>();
            out.put("meta-type", metaClass == SkullMeta.class ? "SKULL"
                : metaClass == PotionMeta.class ? "POTION"
                : metaClass == BookMeta.class ? "BOOK"
                : metaClass == LeatherArmorMeta.class ? "LEATHER_ARMOR" : "UNSPECIFIC");
            if (hasDisplayName()) out.put("display-name", getDisplayName());
            if (hasItemName()) out.put("item-name", getItemName());
            if (hasLore()) out.put("lore", getLore());
            if (hasCustomModelData()) out.put("custom-model-data", customModelData);
            if (unbreakable) out.put("Unbreakable", true);
            if (damage > 0) out.put("Damage", damage);
            if (!enchants.isEmpty()) {
                Map<String, Integer> em = new java.util.LinkedHashMap<>();
                for (var e : enchants.entrySet()) em.put(e.getKey().getKey().toString(), e.getValue());
                out.put("enchants", em);
            }
            if (!storedEnchants.isEmpty()) {
                Map<String, Integer> sm = new java.util.LinkedHashMap<>();
                for (var e : storedEnchants.entrySet()) sm.put(e.getKey().getKey().toString(), e.getValue());
                out.put("stored-enchants", sm);
            }
            if (color != null) out.put("color", color.asRGB());
            if (bookTitle != null) out.put("title", bookTitle);
            if (bookAuthor != null) out.put("author", bookAuthor);
            if (!bookPages.isEmpty()) out.put("pages", getPages());
            return out;
        }

        public String getAsString() {
            String snbt = toComponentsSnbt(asBukkit());
            return snbt == null ? "{}" : "{" + snbt + "}";
        }

        public String getAsComponentString() {
            String snbt = toComponentsSnbt(asBukkit());
            return snbt == null ? "[]" : "[" + snbt + "]";
        }

        public static String toComponentsSnbt(ItemMeta meta) {
            if (meta == null) return null;
            SimpleItemMeta sm = unwrap(meta);
            List<String> parts = new ArrayList<>();
            if (meta.hasDisplayName()) {
                Component dn = meta.displayName();
                String json = dn != null ? RineJson.componentToJson(dn)
                    : RineJson.componentToJson(Component.text(meta.getDisplayName()));
                parts.add("minecraft:custom_name=" + json);
            }
            if (meta.hasItemName()) {
                Component in = meta.itemName();
                String json = in != null ? RineJson.componentToJson(in)
                    : RineJson.componentToJson(Component.text(meta.getItemName()));
                parts.add("minecraft:item_name=" + json);
            }
            if (meta.hasLore()) {
                List<Component> loreComps = meta.lore();
                if (loreComps != null && !loreComps.isEmpty()) {
                    StringBuilder lb = new StringBuilder("minecraft:lore=[");
                    for (int i = 0; i < loreComps.size(); i++) {
                        if (i > 0) lb.append(',');
                        lb.append(RineJson.componentToJson(loreComps.get(i)));
                    }
                    lb.append(']');
                    parts.add(lb.toString());
                }
            }
            Map<Enchantment, Integer> enchs = meta.getEnchants();
            if (enchs != null && !enchs.isEmpty()) {
                StringBuilder eb = new StringBuilder("minecraft:enchantments={");
                boolean first = true;
                for (var e : enchs.entrySet()) {
                    if (!first) eb.append(',');
                    eb.append('"').append(escapeSnbt(e.getKey().getKey().toString())).append("\":").append(e.getValue());
                    first = false;
                }
                eb.append('}');
                parts.add(eb.toString());
            }
            Map<Enchantment, Integer> storedEnchs = sm != null ? sm.getStoredEnchants()
                : (meta instanceof EnchantmentStorageMeta esm ? esm.getStoredEnchants() : Collections.emptyMap());
            if (storedEnchs != null && !storedEnchs.isEmpty()) {
                StringBuilder seb = new StringBuilder("minecraft:stored_enchantments={");
                boolean first = true;
                for (var e : storedEnchs.entrySet()) {
                    if (!first) seb.append(',');
                    seb.append('"').append(escapeSnbt(e.getKey().getKey().toString())).append("\":").append(e.getValue());
                    first = false;
                }
                seb.append('}');
                parts.add(seb.toString());
            }
            org.bukkit.Color dyed = sm != null ? sm.getColor()
                : (meta instanceof LeatherArmorMeta lam && lam.isDyed() ? lam.getColor() : null);
            if (dyed != null) {
                parts.add("minecraft:dyed_color=" + dyed.asRGB());
            }
            org.bukkit.potion.PotionType pt = sm != null ? sm.getBasePotionType()
                : (meta instanceof PotionMeta pm && pm.hasBasePotionType() ? pm.getBasePotionType() : null);
            if (pt != null) {
                parts.add("minecraft:potion_contents={potion:\"" + escapeSnbt(pt.getKey().toString()) + "\"}");
            }
            if (meta.hasCustomModelData()) {
                parts.add("minecraft:custom_model_data={floats:[" + meta.getCustomModelData() + ".0f]}");
            }
            if (meta.isUnbreakable()) {
                parts.add("minecraft:unbreakable={}");
            }
            if (meta instanceof org.bukkit.inventory.meta.Damageable dmg && dmg.hasDamage()) {
                parts.add("minecraft:damage=" + dmg.getDamage());
            }
            if (sm != null && !sm.pdc.isEmpty()) {
                StringBuilder pb = new StringBuilder("minecraft:custom_data={");
                boolean first = true;
                for (var e : sm.pdc.rawEntries().entrySet()) {
                    if (!first) pb.append(',');
                    pb.append('"').append(escapeSnbt(e.getKey().toString())).append("\":").append(encodeSnbtValue(e.getValue()));
                    first = false;
                }
                pb.append('}');
                parts.add(pb.toString());
            } else if (!meta.getPersistentDataContainer().isEmpty()) {
                StringBuilder pb = new StringBuilder("minecraft:custom_data={");
                boolean first = true;
                var pdc = meta.getPersistentDataContainer();
                for (NamespacedKey k : pdc.getKeys()) {
                    if (!first) pb.append(',');
                    String val = pdc.get(k, org.bukkit.persistence.PersistentDataType.STRING);
                    pb.append('"').append(escapeSnbt(k.toString())).append("\":\"").append(escapeSnbt(val == null ? "" : val)).append('"');
                    first = false;
                }
                pb.append('}');
                parts.add(pb.toString());
            }
            return parts.isEmpty() ? null : String.join(",", parts);
        }

        public static SimpleItemMeta fromComponentsSnbt(String snbt) {
            return fromComponentsSnbt(null, snbt);
        }

        public static SimpleItemMeta fromComponentsSnbt(Material material, String snbt) {
            SimpleItemMeta meta = new SimpleItemMeta(metaInterfaceFor(material));
            if (snbt == null) return meta;
            String body = snbt.trim();
            if ((body.startsWith("{") && body.endsWith("}")) || (body.startsWith("[") && body.endsWith("]"))) {
                body = body.substring(1, body.length() - 1).trim();
            }
            if (body.isEmpty()) return meta;

            for (String entry : splitTopLevel(body, ',')) {
                int eq = findTopLevelChar(entry, '=');
                if (eq <= 0) continue;
                String rawKey = unquoteSnbt(entry.substring(0, eq).trim());
                String val = entry.substring(eq + 1).trim();
                String key = rawKey.startsWith("minecraft:") ? rawKey.substring("minecraft:".length()) : rawKey;
                switch (key) {
                    case "custom_name" -> meta.displayName(parseSnbtComponent(val));
                    case "item_name" -> meta.itemName(parseSnbtComponent(val));
                    case "lore" -> {
                        String inner = stripBrackets(val, '[', ']');
                        List<Component> lore = new ArrayList<>();
                        for (String el : splitTopLevel(inner, ',')) {
                            if (!el.isBlank()) lore.add(parseSnbtComponent(el.trim()));
                        }
                        meta.lore(lore);
                    }
                    case "enchantments" -> parseEnchantMap(val, meta, false);
                    case "stored_enchantments" -> parseEnchantMap(val, meta, true);
                    case "dyed_color" -> {
                        try {
                            int rgb = Integer.parseInt(val.trim());
                            meta.setColor(org.bukkit.Color.fromRGB(rgb & 0xFFFFFF));
                        } catch (NumberFormatException ignored) {}
                    }
                    case "potion_contents" -> {
                        String inner = stripBrackets(val, '{', '}');
                        for (String pe : splitTopLevel(inner, ',')) {
                            int col = findTopLevelChar(pe, ':');
                            if (col <= 0) continue;
                            String pk = unquoteSnbt(pe.substring(0, col).trim());
                            if ("potion".equals(pk)) {
                                String pv = unquoteSnbt(pe.substring(col + 1).trim());
                                NamespacedKey nk = NamespacedKey.fromString(pv);
                                if (nk != null) {
                                    org.bukkit.potion.PotionType pt = org.bukkit.Registry.POTION.get(nk);
                                    if (pt != null) meta.setBasePotionType(pt);
                                }
                            }
                        }
                    }
                    case "custom_model_data" -> {
                        String trimmed = val.trim();
                        if (trimmed.startsWith("{")) {
                            String inner = stripBrackets(trimmed, '{', '}');
                            for (String ce : splitTopLevel(inner, ',')) {
                                int col = findTopLevelChar(ce, ':');
                                if (col <= 0) continue;
                                if ("floats".equals(unquoteSnbt(ce.substring(0, col).trim()))) {
                                    String arrInner = stripBrackets(ce.substring(col + 1).trim(), '[', ']');
                                    List<String> elems = splitTopLevel(arrInner, ',');
                                    if (!elems.isEmpty()) {
                                        Integer parsed = parseNumberAsInt(elems.get(0));
                                        if (parsed != null) meta.setCustomModelData(parsed);
                                    }
                                }
                            }
                        } else {
                            Integer parsed = parseNumberAsInt(trimmed);
                            if (parsed != null) meta.setCustomModelData(parsed);
                        }
                    }
                    case "unbreakable" -> meta.setUnbreakable(!"false".equalsIgnoreCase(val.trim()));
                    case "damage" -> {
                        Integer dmg = parseNumberAsInt(val);
                        if (dmg != null) meta.setDamage(dmg);
                    }
                    case "custom_data" -> parseCustomDataMap(val, meta.pdc.asBukkit());
                    default -> {}
                }
            }
            return meta;
        }

        private static Component parseSnbtComponent(String val) {
            String trimmed = val.trim();
            try {
                return GsonComponentSerializer.gson().deserialize(trimmed);
            } catch (Throwable ignored) {
                return Component.text(unquoteSnbt(trimmed));
            }
        }

        private static void parseEnchantMap(String val, SimpleItemMeta meta, boolean stored) {
            String inner = stripBrackets(val, '{', '}');
            for (String ee : splitTopLevel(inner, ',')) {
                int col = findTopLevelChar(ee, ':');
                if (col <= 0) continue;
                String k = unquoteSnbt(ee.substring(0, col).trim());
                Integer lvl = parseNumberAsInt(ee.substring(col + 1).trim());
                NamespacedKey nk = NamespacedKey.fromString(k);
                if (nk == null || lvl == null) continue;
                Enchantment ench = org.bukkit.Registry.ENCHANTMENT.get(nk);
                if (ench == null) continue;
                if (stored) meta.addStoredEnchant(ench, lvl, true);
                else meta.addEnchant(ench, lvl, true);
            }
        }

        @SuppressWarnings("unchecked")
        private static void parseCustomDataMap(String val, PersistentDataContainer pdc) {
            String inner = stripBrackets(val, '{', '}');
            for (String pe : splitTopLevel(inner, ',')) {
                int col = findTopLevelChar(pe, ':');
                if (col <= 0) continue;
                String k = unquoteSnbt(pe.substring(0, col).trim());
                String rawVal = pe.substring(col + 1).trim();
                NamespacedKey nk = NamespacedKey.fromString(k);
                if (nk == null) continue;
                Object decoded = decodeSnbtValue(rawVal);
                if (decoded instanceof String s) pdc.set(nk, org.bukkit.persistence.PersistentDataType.STRING, s);
                else if (decoded instanceof Integer i) pdc.set(nk, org.bukkit.persistence.PersistentDataType.INTEGER, i);
                else if (decoded instanceof Long l) pdc.set(nk, org.bukkit.persistence.PersistentDataType.LONG, l);
                else if (decoded instanceof Float f) pdc.set(nk, org.bukkit.persistence.PersistentDataType.FLOAT, f);
                else if (decoded instanceof Double d) pdc.set(nk, org.bukkit.persistence.PersistentDataType.DOUBLE, d);
                else if (decoded instanceof Byte b) pdc.set(nk, org.bukkit.persistence.PersistentDataType.BYTE, b);
                else if (decoded instanceof Short s) pdc.set(nk, org.bukkit.persistence.PersistentDataType.SHORT, s);
                else if (decoded instanceof byte[] bs) pdc.set(nk, org.bukkit.persistence.PersistentDataType.BYTE_ARRAY, bs);
                else if (decoded instanceof int[] is) pdc.set(nk, org.bukkit.persistence.PersistentDataType.INTEGER_ARRAY, is);
                else if (decoded instanceof long[] ls) pdc.set(nk, org.bukkit.persistence.PersistentDataType.LONG_ARRAY, ls);
            }
        }

        private static Object decodeSnbtValue(String raw) {
            String s = raw.trim();
            if (s.isEmpty()) return "";
            if ((s.startsWith("\"") && s.endsWith("\"")) || (s.startsWith("'") && s.endsWith("'"))) {
                return unquoteSnbt(s);
            }
            if (s.startsWith("[B;") && s.endsWith("]")) {
                List<String> els = splitTopLevel(s.substring(3, s.length() - 1), ',');
                byte[] out = new byte[els.size()];
                for (int i = 0; i < els.size(); i++) {
                    String t = els.get(i).trim();
                    if (t.endsWith("b") || t.endsWith("B")) t = t.substring(0, t.length() - 1);
                    try { out[i] = Byte.parseByte(t); } catch (NumberFormatException ignored) {}
                }
                return out;
            }
            if (s.startsWith("[I;") && s.endsWith("]")) {
                List<String> els = splitTopLevel(s.substring(3, s.length() - 1), ',');
                int[] out = new int[els.size()];
                for (int i = 0; i < els.size(); i++) {
                    try { out[i] = Integer.parseInt(els.get(i).trim()); } catch (NumberFormatException ignored) {}
                }
                return out;
            }
            if (s.startsWith("[L;") && s.endsWith("]")) {
                List<String> els = splitTopLevel(s.substring(3, s.length() - 1), ',');
                long[] out = new long[els.size()];
                for (int i = 0; i < els.size(); i++) {
                    String t = els.get(i).trim();
                    if (t.endsWith("l") || t.endsWith("L")) t = t.substring(0, t.length() - 1);
                    try { out[i] = Long.parseLong(t); } catch (NumberFormatException ignored) {}
                }
                return out;
            }
            char last = s.charAt(s.length() - 1);
            String body = s.substring(0, s.length() - 1);
            try {
                if (last == 'L' || last == 'l') return Long.parseLong(body);
                if (last == 'f' || last == 'F') return Float.parseFloat(body);
                if (last == 'd' || last == 'D') return Double.parseDouble(body);
                if (last == 'b' || last == 'B') return Byte.parseByte(body);
                if (last == 's' || last == 'S') return Short.parseShort(body);
                return Integer.parseInt(s);
            } catch (NumberFormatException ignored) {
                return s;
            }
        }

        private static Integer parseNumberAsInt(String raw) {
            if (raw == null) return null;
            String s = raw.trim();
            if (s.isEmpty()) return null;
            char last = s.charAt(s.length() - 1);
            if (last == 'f' || last == 'F' || last == 'd' || last == 'D' || last == 'L' || last == 'l'
                || last == 'b' || last == 'B' || last == 's' || last == 'S') {
                s = s.substring(0, s.length() - 1);
            }
            try {
                return Integer.valueOf((int) Math.round(Double.parseDouble(s)));
            } catch (NumberFormatException e) {
                return null;
            }
        }

        private static String stripBrackets(String s, char open, char close) {
            String t = s.trim();
            if (t.length() >= 2 && t.charAt(0) == open && t.charAt(t.length() - 1) == close) {
                return t.substring(1, t.length() - 1).trim();
            }
            return t;
        }

        private static int findTopLevelChar(String s, char target) {
            int depth = 0;
            char quote = 0;
            for (int i = 0; i < s.length(); i++) {
                char c = s.charAt(i);
                if (quote != 0) {
                    if (c == '\\') { i++; continue; }
                    if (c == quote) quote = 0;
                } else {
                    if (c == '"' || c == '\'') quote = c;
                    else if (c == '{' || c == '[') depth++;
                    else if (c == '}' || c == ']') depth = Math.max(0, depth - 1);
                    else if (c == target && depth == 0) return i;
                }
            }
            return -1;
        }

        private static List<String> splitTopLevel(String s, char sep) {
            List<String> out = new ArrayList<>();
            if (s == null || s.isEmpty()) return out;
            int depth = 0;
            char quote = 0;
            int start = 0;
            for (int i = 0; i < s.length(); i++) {
                char c = s.charAt(i);
                if (quote != 0) {
                    if (c == '\\') { i++; continue; }
                    if (c == quote) quote = 0;
                } else {
                    if (c == '"' || c == '\'') quote = c;
                    else if (c == '{' || c == '[') depth++;
                    else if (c == '}' || c == ']') depth = Math.max(0, depth - 1);
                    else if (c == sep && depth == 0) {
                        String part = s.substring(start, i).trim();
                        if (!part.isEmpty()) out.add(part);
                        start = i + 1;
                    }
                }
            }
            String tail = s.substring(start).trim();
            if (!tail.isEmpty()) out.add(tail);
            return out;
        }

        private static String unquoteSnbt(String s) {
            if (s == null || s.length() < 2) return s == null ? "" : s;
            char q = s.charAt(0);
            if ((q == '"' || q == '\'') && s.charAt(s.length() - 1) == q) {
                StringBuilder sb = new StringBuilder(s.length() - 2);
                for (int i = 1; i < s.length() - 1; i++) {
                    char c = s.charAt(i);
                    if (c == '\\' && i + 1 < s.length() - 1) {
                        char n = s.charAt(++i);
                        switch (n) {
                            case 'n' -> sb.append('\n');
                            case 'r' -> sb.append('\r');
                            case 't' -> sb.append('\t');
                            default -> sb.append(n);
                        }
                    } else {
                        sb.append(c);
                    }
                }
                return sb.toString();
            }
            return s;
        }

        private static String escapeSnbt(String s) {
            if (s == null) return "";
            return s.replace("\\", "\\\\").replace("\"", "\\\"").replace("\n", "\\n").replace("\r", "\\r");
        }

        private static String encodeSnbtValue(Object v) {
            if (v instanceof Integer i) return Integer.toString(i);
            if (v instanceof Long l) return l + "L";
            if (v instanceof Float f) return f + "f";
            if (v instanceof Double d) return d + "d";
            if (v instanceof Byte b) return b + "b";
            if (v instanceof Short s) return s + "s";
            if (v instanceof byte[] bs) {
                StringBuilder sb = new StringBuilder("[B;");
                for (int i = 0; i < bs.length; i++) {
                    if (i > 0) sb.append(',');
                    sb.append(bs[i]).append('b');
                }
                return sb.append(']').toString();
            }
            if (v instanceof int[] is) {
                StringBuilder sb = new StringBuilder("[I;");
                for (int i = 0; i < is.length; i++) {
                    if (i > 0) sb.append(',');
                    sb.append(is[i]);
                }
                return sb.append(']').toString();
            }
            if (v instanceof long[] ls) {
                StringBuilder sb = new StringBuilder("[L;");
                for (int i = 0; i < ls.length; i++) {
                    if (i > 0) sb.append(',');
                    sb.append(ls[i]).append('L');
                }
                return sb.append(']').toString();
            }
            return "\"" + escapeSnbt(String.valueOf(v)) + "\"";
        }

        public synchronized ItemMeta clone() {
            SimpleItemMeta copy = new SimpleItemMeta(this.metaClass);
            copy.displayName = this.displayName;
            copy.adventureName = this.adventureName;
            copy.itemName = this.itemName;
            copy.adventureItemName = this.adventureItemName;
            copy.localizedName = this.localizedName;
            copy.adventureLore.addAll(this.adventureLore);
            copy.customModelData = this.customModelData;
            copy.unbreakable = this.unbreakable;
            copy.damage = this.damage;
            copy.maxDamage = this.maxDamage;
            copy.enchants.putAll(this.enchants);
            copy.storedEnchants.putAll(this.storedEnchants);
            copy.itemFlags.addAll(this.itemFlags);
            this.pdc.copyTo(copy.pdc.asBukkit(), true);
            copy.owningPlayer = this.owningPlayer;
            copy.playerProfile = this.playerProfile;
            copy.basePotionType = this.basePotionType;
            copy.customEffects.addAll(this.customEffects);
            copy.color = this.color;
            copy.bookTitle = this.bookTitle;
            copy.adventureBookTitle = this.adventureBookTitle;
            copy.bookAuthor = this.bookAuthor;
            copy.adventureBookAuthor = this.adventureBookAuthor;
            copy.bookPages.addAll(this.bookPages);
            copy.bookGeneration = this.bookGeneration;
            copy.trim = this.trim;
            return copy.asBukkit();
        }
    }
}
