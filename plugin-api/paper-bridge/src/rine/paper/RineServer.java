package rine.paper;

import net.kyori.adventure.text.Component;
import net.minecraft.server.MinecraftServer;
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
import org.bukkit.inventory.meta.BookMeta;
import org.bukkit.inventory.meta.ItemMeta;
import org.bukkit.inventory.meta.LeatherArmorMeta;
import org.bukkit.inventory.meta.PotionMeta;
import org.bukkit.inventory.meta.SkullMeta;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.plugin.PluginManager;
import org.bukkit.plugin.ServicesManager;
import org.bukkit.plugin.SimplePluginManager;
import org.bukkit.plugin.SimpleServicesManager;
import org.bukkit.plugin.messaging.Messenger;
import org.bukkit.scheduler.BukkitScheduler;
import org.bukkit.scoreboard.ScoreboardManager;

import java.io.File;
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

/**
 * Official Paper 26.3 `org.bukkit.Server` backend for Rine.
 * Provides real `SimplePluginManager`, `SimpleServicesManager`, `SimpleCommandMap`,
 * L1-cached `RinePlayer`/`RineWorld` maps, and direct `NativeBridge` actions.
 */
@SuppressWarnings("deprecation")
public final class RineServer {
    private static volatile RineServer INSTANCE;

    private final Server bukkitServer;
    private final MinecraftServer nmsServer;
    private final Logger logger = Logger.getLogger("Rine");
    private final SimpleCommandMap commandMap;
    private final RinePluginManager pluginManager = new RinePluginManager();
    private final RineMessenger messenger = new RineMessenger();
    private final SimpleServicesManager servicesManager = new SimpleServicesManager();
    private final RineScheduler scheduler = new RineScheduler();
    private final RineScoreboardManager scoreboardManager = new RineScoreboardManager();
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

    private final Map<String, RinePlayer> playersByName = new ConcurrentHashMap<>();
    private final Map<UUID, RinePlayer> playersByUuid = new ConcurrentHashMap<>();
    private final Map<UUID, OfflinePlayer> offlineByUuid = new ConcurrentHashMap<>();
    private final Map<NamespacedKey, KeyedBossBar> keyedBossBars = new ConcurrentHashMap<>();
    private final Map<String, RineWorld> worldsByName = new ConcurrentHashMap<>();
    private final Map<UUID, RineWorld> worldsByUuid = new ConcurrentHashMap<>();

    private RineServer() {
        this.primaryThread = Thread.currentThread();
        this.nmsServer = new MinecraftServer(this);
        Server proxy = Proxies.implement(Server.class, this);
        this.bukkitServer = new CraftServer(proxy, this, nmsServer);
        this.commandMap = new SimpleCommandMap(bukkitServer, new java.util.HashMap<>());
        this.consoleSender = Proxies.implement(ConsoleCommandSender.class, new Object() {
            public String getName() { return "CONSOLE"; }
            public boolean isOp() { return true; }
            public boolean hasPermission(String p) { return true; }
            public void sendMessage(String msg) { rine.api.Log.info(msg); }
            public void sendMessage(Component msg) { rine.api.Log.info(RineJson.componentToPlain(msg)); }
            public Server getServer() { return bukkitServer; }
        });
        this.itemFactory = Proxies.implement(ItemFactory.class, new Object() {
            public ItemMeta getItemMeta(Material material) {
                SimpleItemMeta delegate = new SimpleItemMeta();
                Class<? extends ItemMeta> iface = ItemMeta.class;
                if (material != null) {
                    String mn = material.name();
                    if (mn.equals("PLAYER_HEAD") || mn.equals("PLAYER_WALL_HEAD")) iface = SkullMeta.class;
                    else if (mn.equals("POTION") || mn.equals("SPLASH_POTION") || mn.equals("LINGERING_POTION") || mn.equals("TIPPED_ARROW")) iface = PotionMeta.class;
                    else if (mn.equals("WRITABLE_BOOK") || mn.equals("WRITTEN_BOOK")) iface = BookMeta.class;
                    else if (mn.startsWith("LEATHER_")) iface = LeatherArmorMeta.class;
                }
                return Proxies.implement(iface, delegate);
            }
            public boolean isApplicable(ItemMeta meta, ItemStack stack) { return true; }
            public boolean isApplicable(ItemMeta meta, Material material) { return true; }
            public boolean equals(ItemMeta m1, ItemMeta m2) { return m1 == m2; }
            public ItemMeta asMetaFor(ItemMeta meta, ItemStack stack) { return meta; }
            public ItemMeta asMetaFor(ItemMeta meta, Material material) { return meta; }
        });
        this.unsafeValues = Proxies.implement(UnsafeValues.class, new Object() {
            public int getDataVersion() { return 5023; }
            public void checkSupported(org.bukkit.plugin.PluginDescriptionFile pdf) {}
            public byte[] processClass(org.bukkit.plugin.PluginDescriptionFile pdf, String path, byte[] clazz) { return clazz; }
            public Material getMaterial(String material, int version) {
                Material m = Material.matchMaterial(material);
                return m != null ? m : Material.AIR;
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

    public Server asBukkit() { return bukkitServer; }
    public MinecraftServer nmsServer() { return nmsServer; }
    public RineScheduler schedulerImpl() { return scheduler; }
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
        RinePlayer p = new RinePlayer(name, uuid, worldsByName.get("world"), nmsServer);
        playersByName.put(name.toLowerCase(), p);
        playersByUuid.put(p.getUniqueId(), p);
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

    public RinePlayer trackQuit(String name) {
        RinePlayer p = playersByName.remove(name.toLowerCase());
        if (p != null) {
            p.setOnline(false);
            playersByUuid.remove(p.getUniqueId());
            nmsServer.getPlayerList().removePlayer(p.nmsHandle());
            p.nmsHandle().disconnect();
        }
        return p;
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
        return offlineByUuid.computeIfAbsent(id, uid -> createOfflinePlayer(uid, uid.toString().substring(0, 8)));
    }

    public OfflinePlayer getOfflinePlayer(String name) {
        if (name == null) return null;
        RinePlayer online = playersByName.get(name.toLowerCase());
        if (online != null) return online.asBukkit();
        UUID uid = UUID.nameUUIDFromBytes(("OfflinePlayer:" + name).getBytes(StandardCharsets.UTF_8));
        return offlineByUuid.computeIfAbsent(uid, u -> createOfflinePlayer(u, name));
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
        return Proxies.implement(OfflinePlayer.class, new Object() {
            private boolean op = false;
            public boolean isOnline() { return playersByUuid.containsKey(uid); }
            public String getName() { return name; }
            public UUID getUniqueId() { return uid; }
            public Player getPlayer() { return RineServer.this.getPlayer(uid); }
            public boolean isOp() { return op; }
            public void setOp(boolean v) { op = v; }
            public boolean hasPlayedBefore() { return true; }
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
        return commandMap.dispatch(sender, commandLine);
    }

    public Inventory createInventory(InventoryHolder owner, int size, String title) {
        ItemStack[] arr = new ItemStack[size];
        return Proxies.implement(Inventory.class, new Object() {
            public int getSize() { return arr.length; }
            public ItemStack getItem(int i) { return i >= 0 && i < arr.length ? arr[i] : null; }
            public void setItem(int i, ItemStack s) { if (i >= 0 && i < arr.length) arr[i] = s; }
            public ItemStack[] getContents() { return arr.clone(); }
            public void clear() { for (int i = 0; i < arr.length; i++) arr[i] = null; }
            public InventoryHolder getHolder() { return owner; }
        });
    }

    public Inventory createInventory(InventoryHolder owner, int size, Component title) {
        return createInventory(owner, size, RineJson.componentToPlain(title));
    }

    public static final class SimpleItemMeta {
        private String displayName;
        private Component adventureName;
        private List<String> lore = new ArrayList<>();
        private Integer customModelData;
        private boolean unbreakable;
        private final Map<Enchantment, Integer> enchants = new java.util.LinkedHashMap<>();
        private final java.util.Set<ItemFlag> itemFlags = new java.util.LinkedHashSet<>();
        private final RinePersistentDataContainer pdc = new RinePersistentDataContainer();
        public boolean hasDisplayName() { return displayName != null || adventureName != null; }
        public String getDisplayName() { return displayName != null ? displayName : RineJson.componentToPlain(adventureName); }
        public void setDisplayName(String name) { this.displayName = name; }
        public Component displayName() { return adventureName != null ? adventureName : (displayName != null ? Component.text(displayName) : null); }
        public void displayName(Component name) { this.adventureName = name; }
        public boolean hasLore() { return !lore.isEmpty(); }
        public List<String> getLore() { return new ArrayList<>(lore); }
        public void setLore(List<String> l) { this.lore = l == null ? new ArrayList<>() : new ArrayList<>(l); }
        public boolean hasCustomModelData() { return customModelData != null; }
        public int getCustomModelData() { return customModelData == null ? 0 : customModelData; }
        public void setCustomModelData(Integer d) { this.customModelData = d; }
        public boolean isUnbreakable() { return unbreakable; }
        public void setUnbreakable(boolean u) { this.unbreakable = u; }
        public boolean hasEnchants() { return !enchants.isEmpty(); }
        public boolean hasEnchant(Enchantment ench) { return ench != null && enchants.containsKey(ench); }
        public int getEnchantLevel(Enchantment ench) { return ench == null ? 0 : enchants.getOrDefault(ench, 0); }
        public Map<Enchantment, Integer> getEnchants() { return Collections.unmodifiableMap(new java.util.LinkedHashMap<>(enchants)); }
        public boolean addEnchant(Enchantment ench, int level, boolean ignoreLevelRestriction) {
            if (ench == null) return false;
            enchants.put(ench, level);
            return true;
        }
        public boolean removeEnchant(Enchantment ench) { return ench != null && enchants.remove(ench) != null; }
        public boolean hasConflictingEnchant(Enchantment ench) { return false; }
        public void addItemFlags(ItemFlag... flags) { if (flags != null) Collections.addAll(itemFlags, flags); }
        public void removeItemFlags(ItemFlag... flags) { if (flags != null) for (ItemFlag f : flags) itemFlags.remove(f); }
        public java.util.Set<ItemFlag> getItemFlags() { return Collections.unmodifiableSet(new java.util.LinkedHashSet<>(itemFlags)); }
        public boolean hasItemFlag(ItemFlag flag) { return flag != null && itemFlags.contains(flag); }
        public PersistentDataContainer getPersistentDataContainer() { return pdc.asBukkit(); }
        public ItemMeta clone() {
            SimpleItemMeta copy = new SimpleItemMeta();
            copy.displayName = this.displayName;
            copy.adventureName = this.adventureName;
            copy.lore = new ArrayList<>(this.lore);
            copy.customModelData = this.customModelData;
            copy.unbreakable = this.unbreakable;
            copy.enchants.putAll(this.enchants);
            copy.itemFlags.addAll(this.itemFlags);
            return Proxies.implement(ItemMeta.class, copy);
        }
    }
}
