package rine.paper;

import com.mojang.authlib.GameProfile;
import io.papermc.paper.connection.PlayerGameConnection;
import io.papermc.paper.threadedregions.scheduler.EntityScheduler;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.title.Title;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerPlayer;
import org.bukkit.GameMode;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.Particle;
import org.bukkit.Sound;
import org.bukkit.World;
import org.bukkit.block.data.BlockData;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Player;
import org.bukkit.entity.Pose;
import org.bukkit.event.inventory.InventoryCloseEvent;
import org.bukkit.event.inventory.InventoryOpenEvent;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryView;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.PlayerInventory;
import org.bukkit.inventory.meta.ItemMeta;
import org.bukkit.permissions.PermissibleBase;
import org.bukkit.permissions.Permission;
import org.bukkit.permissions.PermissionAttachment;
import org.bukkit.permissions.PermissionAttachmentInfo;
import org.bukkit.permissions.PermissionDefault;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.plugin.Plugin;
import org.bukkit.potion.PotionEffect;
import org.bukkit.scoreboard.Scoreboard;
import org.bukkit.util.Vector;

import java.net.InetSocketAddress;
import java.net.SocketAddress;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.ListIterator;
import java.util.Locale;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;

/**
 * L1-cached Bukkit Player backed by Rine's NativeBridge.
 * Hot getters (getName, getUniqueId, getLocation, getWorld) run in ~5ns with 0 JNI calls;
 * mutations push structured JSON Actions directly to Rust's lock-free channel.
 */
@SuppressWarnings("deprecation")
public final class RinePlayer {
    private final String name;
    private final UUID uuid;
    private volatile RineWorld world;
    private volatile double x, y = 64.0, z;
    private volatile float yaw, pitch;
    private volatile double health = 20.0;
    private volatile int foodLevel = 20;
    private volatile GameMode gameMode = GameMode.SURVIVAL;
    private volatile boolean op = false;
    private volatile boolean online = true;
    private final Player bukkitPlayer;
    private final ServerPlayer nmsPlayer;
    private final PlayerInventory inventory;
    private final ItemStack[] slots = new ItemStack[41];
    private volatile int heldItemSlot = 0;
    private volatile ItemStack cursorItem;
    private final RinePersistentDataContainer pdc = new RinePersistentDataContainer();
    private volatile Scoreboard scoreboard;
    private volatile Vector velocity = new Vector(0, 0, 0);
    private volatile int expLevel = 0;
    private volatile float expProgress = 0.0f;
    private volatile boolean sneaking = false;
    private volatile boolean sprinting = false;
    private volatile boolean onGround = true;
    private volatile boolean eidSynced = false;
    private volatile long lastStateSyncMs = 0L;
    private volatile long lastLocalStateWriteMs = 0L;
    private volatile long lastInvSyncMs = 0L;
    private volatile long lastInvWriteMs = 0L;
    private volatile Entity vehicle = null;
    private final List<Entity> passengers = new java.util.concurrent.CopyOnWriteArrayList<>();

    private final Set<String> listeningChannels = ConcurrentHashMap.newKeySet();
    private volatile InetSocketAddress address = new InetSocketAddress("127.0.0.1", 0);
    private volatile int ping = 1;
    private volatile String localeStr = "en_us";
    private volatile String clientBrandName = "vanilla";
    private final EntityScheduler entityScheduler;
    private final Player.Spigot spigotPlayer;
    private final PlayerGameConnection gameConnection;
    private final RineInventoryView defaultView;
    private volatile RineInventoryView activeView;
    private volatile long lastVirtualOpenMs = 0L;

    public RinePlayer(String name, String uuidStr, RineWorld world, MinecraftServer nmsServer) {
        this.name = name;
        UUID parsed;
        try {
            parsed = (uuidStr != null && !uuidStr.isEmpty())
                ? UUID.fromString(uuidStr)
                : UUID.nameUUIDFromBytes(("OfflinePlayer:" + name).getBytes(StandardCharsets.UTF_8));
        } catch (IllegalArgumentException e) {
            parsed = UUID.nameUUIDFromBytes(("OfflinePlayer:" + name).getBytes(StandardCharsets.UTF_8));
        }
        this.uuid = parsed;
        this.world = world;
        this.pdc.bindScope("player:" + parsed);
        this.inventory = Proxies.implement(PlayerInventory.class, new InvDelegate());
        GameProfile profile = new GameProfile(parsed, name);
        this.nmsPlayer = new ServerPlayer(nmsServer, world.nmsLevel(), profile, this);
        Player proxy = Proxies.implement(Player.class, this);
        this.bukkitPlayer = new CraftPlayer(proxy, nmsPlayer);
        this.scoreboard = RineServer.get().getScoreboardManager().getMainScoreboard();
        this.entityScheduler = RineServer.get().paperSchedulersImpl().entityScheduler(() -> online);
        this.defaultView = new RineInventoryView(
            new RineInventory(bukkitPlayer, InventoryType.CRAFTING, 5, InventoryType.CRAFTING.defaultTitle()).asBukkit(),
            inventory,
            bukkitPlayer,
            InventoryType.CRAFTING,
            InventoryType.CRAFTING.defaultTitle()
        );
        this.spigotPlayer = new Player.Spigot() {
            @Override public InetSocketAddress getRawAddress() { return address; }
            @Override public void respawn() { /* handled by server respawn */ }
            @Override public int getPing() { return ping; }
            @Override public void sendMessage(net.md_5.bungee.api.chat.BaseComponent component) {
                if (component != null) RinePlayer.this.sendMessage(component.toPlainText());
            }
            @Override public void sendMessage(net.md_5.bungee.api.chat.BaseComponent... components) {
                if (components != null) RinePlayer.this.sendMessage(net.md_5.bungee.api.chat.TextComponent.toPlainText(components));
            }
        };
        this.gameConnection = Proxies.implement(PlayerGameConnection.class, new Object() {
            public Player getPlayer() { return bukkitPlayer; }
            public String getClientBrandName() { return clientBrandName; }
            public void sendPluginMessage(Plugin source, String channel, byte[] message) {
                RinePlayer.this.sendPluginMessage(source, channel, message);
            }
            public Set<String> getListeningPluginChannels() {
                return RinePlayer.this.getListeningPluginChannels();
            }
        });
    }

    public Player asBukkit() { return bukkitPlayer; }
    public ServerPlayer nmsHandle() { return nmsPlayer; }
    public String getName() { return name; }
    public UUID getUniqueId() { return uuid; }
    public boolean isOnline() { return online; }
    public void setOnline(boolean online) { this.online = online; }
    public World getWorld() { refreshStateIfStale(); return world.asBukkit(); }
    public Location getLocation() { refreshStateIfStale(); return new Location(world.asBukkit(), x, y, z, yaw, pitch); }
    public Location getEyeLocation() { refreshStateIfStale(); return new Location(world.asBukkit(), x, y + (sneaking ? 1.27 : 1.62), z, yaw, pitch); }
    public EntityScheduler getScheduler() { return entityScheduler; }
    public Player.Spigot spigot() { return spigotPlayer; }
    public PlayerGameConnection getConnection() { return gameConnection; }

    public int peekEntityId() {
        return nmsPlayer.getId();
    }

    public boolean isEidSynced() {
        return eidSynced;
    }

    public int getEntityId() {
        if (!eidSynced && NativeBridge.isNativeReady()) {
            refreshStateNow();
        }
        return nmsPlayer.getId();
    }

    private void refreshStateIfStale() {
        long now = System.currentTimeMillis();
        if (now - lastStateSyncMs < 1000L || now - lastLocalStateWriteMs < 250L || !NativeBridge.isNativeReady()) return;
        refreshStateNow();
    }

    private void refreshStateNow() {
        lastStateSyncMs = System.currentTimeMillis();
        try {
            com.google.gson.JsonObject res = RineJson.parseObject(
                NativeBridge.querySync(RineJson.query("player_state", "name", name))
            );
            if (!res.has("name")) return;
            if (res.has("eid")) {
                eidSynced = true;
                int realEid = res.get("eid").getAsInt();
                if (realEid > 0) nmsPlayer.setId(realEid);
            }
            if (res.has("dim")) this.world = RineServer.get().worldForDim(res.get("dim").getAsString());
            if (res.has("pos") && res.get("pos").isJsonArray()) {
                var arr = res.getAsJsonArray("pos");
                if (arr.size() >= 3) {
                    this.x = arr.get(0).getAsDouble();
                    this.y = arr.get(1).getAsDouble();
                    this.z = arr.get(2).getAsDouble();
                    this.nmsPlayer.setPos(x, y, z);
                }
            }
            if (res.has("yaw")) { this.yaw = res.get("yaw").getAsFloat(); this.nmsPlayer.setYRot(yaw); }
            if (res.has("pitch")) { this.pitch = res.get("pitch").getAsFloat(); this.nmsPlayer.setXRot(pitch); }
            if (res.has("health")) this.health = res.get("health").getAsDouble();
            if (res.has("food")) this.foodLevel = res.get("food").getAsInt();
            if (res.has("gamemode")) {
                this.gameMode = switch (res.get("gamemode").getAsInt()) {
                    case 1 -> GameMode.CREATIVE;
                    case 2 -> GameMode.ADVENTURE;
                    case 3 -> GameMode.SPECTATOR;
                    default -> GameMode.SURVIVAL;
                };
            }
            if (res.has("op_level")) {
                boolean newOp = res.get("op_level").getAsInt() > 0;
                if (this.op != newOp) {
                    this.op = newOp;
                    permissible().recalculatePermissions();
                }
            }
        } catch (Throwable ignored) {}
    }

    public boolean isSneaking() { return sneaking; }
    public void setSneaking(boolean sneaking) { this.sneaking = sneaking; }
    public boolean isSprinting() { return sprinting; }
    public void setSprinting(boolean sprinting) { this.sprinting = sprinting; }
    public boolean isOnGround() { return onGround; }
    public int getPing() { return ping; }
    public void setPing(int ping) { this.ping = Math.max(0, ping); }
    public InetSocketAddress getAddress() { return address; }
    public SocketAddress getSocketAddress() { return address; }
    public void setAddress(InetSocketAddress addr) {
        if (addr != null) {
            this.address = addr;
            if (nmsPlayer.connection != null && nmsPlayer.connection.connection != null) {
                nmsPlayer.connection.connection.setRemoteAddress(addr);
            }
        }
    }
    public String getLocale() { return localeStr; }
    public Locale locale() {
        return Locale.forLanguageTag(localeStr.replace('_', '-'));
    }
    public void setLocale(String locale) {
        if (locale != null && !locale.isBlank()) this.localeStr = locale.trim();
    }
    public String getClientBrandName() { return clientBrandName; }
    public void setClientBrandName(String brand) {
        if (brand != null && !brand.isBlank()) this.clientBrandName = brand.trim();
    }
    public Pose getPose() { return sneaking ? Pose.SNEAKING : Pose.STANDING; }

    public void addListeningChannel(String channel) {
        if (channel != null && !channel.isBlank()) listeningChannels.add(channel);
    }

    public void removeListeningChannel(String channel) {
        if (channel != null) listeningChannels.remove(channel);
    }

    public void sendPluginMessage(Plugin source, String channel, byte[] message) {
        if (channel == null || message == null) return;
        String b64 = java.util.Base64.getEncoder().encodeToString(message);
        NativeBridge.pushAction(RineJson.action("send_plugin_message",
            "player", name, "channel", channel, "payload_b64", b64));
    }

    public Set<String> getListeningPluginChannels() {
        return Collections.unmodifiableSet(listeningChannels);
    }

    // ---- Virtual GUI / Open Inventory ----
    public long lastVirtualOpenMs() { return lastVirtualOpenMs; }
    public InventoryView defaultViewBukkit() { return defaultView.asBukkit(); }
    public RineInventoryView activeInventoryView() { return activeView; }

    public void clearActiveInventoryView() {
        RineInventoryView prev = activeView;
        activeView = null;
        if (prev != null) {
            RineInventory top = RineInventory.unwrap(prev.getTopInventory());
            if (top != null) top.removeViewer(bukkitPlayer);
        }
    }

    public InventoryView getOpenInventory() {
        return activeView != null ? activeView.asBukkit() : defaultView.asBukkit();
    }

    public InventoryView openInventory(Inventory inv) {
        if (inv == null) return null;
        RineInventory ri = RineInventory.unwrap(inv);
        Component titleComp = ri != null ? ri.titleComponent() : inv.getType().defaultTitle();
        RineInventoryView view = new RineInventoryView(inv, inventory, bukkitPlayer, inv.getType(), titleComp);
        InventoryOpenEvent openEv = new InventoryOpenEvent(view.asBukkit());
        RineServer.get().pluginManagerImpl().callEvent(openEv);
        if (openEv.isCancelled()) {
            return null;
        }
        if (activeView != null) {
            RineInventoryView prev = activeView;
            clearActiveInventoryView();
            RineServer.get().pluginManagerImpl().callEvent(
                new InventoryCloseEvent(prev.asBukkit(), InventoryCloseEvent.Reason.OPEN_NEW)
            );
        }
        activeView = view;
        lastVirtualOpenMs = System.currentTimeMillis();
        if (ri != null) ri.addViewer(bukkitPlayer);

        int size = inv.getSize();
        int rows = Math.max(1, Math.min(6, (size + 8) / 9));
        List<List<Object>> slotList = new ArrayList<>();
        for (int i = 0; i < size; i++) {
            ItemStack st = inv.getItem(i);
            if (st != null && !st.isEmpty()) {
                String itemId = "minecraft:" + st.getType().name().toLowerCase();
                String snbt = st.hasItemMeta() ? RineServer.SimpleItemMeta.toComponentsSnbt(st.getItemMeta()) : null;
                List<Object> entry = new ArrayList<>(4);
                entry.add(i);
                entry.add(itemId);
                entry.add(st.getAmount());
                entry.add(snbt);
                slotList.add(entry);
            }
        }
        NativeBridge.pushAction(RineJson.action("open_virtual_inventory",
            "player", name, "rows", rows, "title_json", RineJson.componentToJson(titleComp), "slots", slotList));
        return view.asBukkit();
    }

    public void openInventory(InventoryView view) {
        if (view != null && view.getTopInventory() != null) {
            openInventory(view.getTopInventory());
        }
    }

    public void closeInventory() {
        closeInventory(InventoryCloseEvent.Reason.PLUGIN);
    }

    public void closeInventory(InventoryCloseEvent.Reason reason) {
        RineInventoryView cur = activeView;
        clearActiveInventoryView();
        NativeBridge.pushAction(RineJson.action("close_virtual_inventory", "player", name));
        if (cur != null) {
            RineServer.get().pluginManagerImpl().callEvent(
                new InventoryCloseEvent(cur.asBukkit(), reason != null ? reason : InventoryCloseEvent.Reason.PLUGIN)
            );
        }
    }

    public void updateInventory() {
        ItemStack[] snap;
        synchronized (slots) {
            snap = slots.clone();
        }
        for (int i = 0; i < snap.length; i++) {
            if (snap[i] != null && !snap[i].isEmpty()) {
                pushInventorySlot(i, snap[i]);
            }
        }
    }

    public void setLocalSlotQuiet(int bukkitSlot, ItemStack item) {
        if (bukkitSlot < 0 || bukkitSlot >= slots.length) return;
        synchronized (slots) {
            slots[bukkitSlot] = (item == null || item.isEmpty()) ? null : item;
        }
    }

    public void playSound(Location loc, Sound sound, float volume, float pitch) {
        if (loc == null || sound == null) return;
        playSound(loc, sound.getKey().toString(), volume, pitch);
    }

    public void playSound(Location loc, String sound, float volume, float pitch) {
        if (loc == null || sound == null) return;
        NativeBridge.pushAction(RineJson.action("play_sound",
            "player", name, "dim", world.getDimKey(), "sound", sound,
            "x", loc.getX(), "y", loc.getY(), "z", loc.getZ(), "volume", volume, "pitch", pitch));
    }

    public void spawnParticle(Particle particle, Location loc, int count) {
        if (loc != null) spawnParticle(particle, loc.getX(), loc.getY(), loc.getZ(), count, 0, 0, 0, 0);
    }

    public void spawnParticle(Particle particle, Location loc, int count, double dx, double dy, double dz, double speed) {
        if (loc != null) spawnParticle(particle, loc.getX(), loc.getY(), loc.getZ(), count, dx, dy, dz, speed);
    }

    public void spawnParticle(Particle particle, double x, double y, double z, int count, double dx, double dy, double dz, double speed) {
        if (particle == null) return;
        NativeBridge.pushAction(RineJson.action("spawn_particle",
            "player", name, "dim", world.getDimKey(), "particle", "minecraft:" + particle.name().toLowerCase(),
            "x", x, "y", y, "z", z, "count", count, "dx", (float) dx, "dy", (float) dy, "dz", (float) dz, "speed", (float) speed));
    }

    public void sendBlockChange(Location loc, BlockData block) {
        if (loc == null || block == null) return;
        NativeBridge.pushAction(RineJson.action("send_block_change",
            "player", name, "x", loc.getBlockX(), "y", loc.getBlockY(), "z", loc.getBlockZ(), "block", block.getAsString()));
    }

    public void sendBlockChange(Location loc, Material material, byte data) {
        if (loc == null || material == null) return;
        sendBlockChange(loc, RineBlockData.of(material));
    }

    public boolean isInsideVehicle() { return vehicle != null; }
    public Entity getVehicle() { return vehicle; }
    public void setVehicleInternal(Entity v) { this.vehicle = v; }
    public boolean leaveVehicle() {
        if (vehicle == null) return false;
        int vid = vehicle.getEntityId();
        vehicle = null;
        NativeBridge.pushAction(RineJson.action("remove_passenger", "vehicle_id", vid, "passenger_id", getEntityId()));
        return true;
    }
    public List<Entity> getPassengers() { return Collections.unmodifiableList(passengers); }
    public boolean addPassenger(Entity passenger) {
        if (passenger == null) return false;
        passengers.add(passenger);
        NativeBridge.pushAction(RineJson.action("add_passenger", "vehicle_id", getEntityId(), "passenger_id", passenger.getEntityId()));
        return true;
    }
    public boolean removePassenger(Entity passenger) {
        if (passenger == null) return false;
        passengers.remove(passenger);
        NativeBridge.pushAction(RineJson.action("remove_passenger", "vehicle_id", getEntityId(), "passenger_id", passenger.getEntityId()));
        return true;
    }
    public boolean eject() {
        if (passengers.isEmpty()) return false;
        passengers.clear();
        NativeBridge.pushAction(RineJson.action("eject_passengers", "entity_id", getEntityId()));
        return true;
    }

    public void updatePos(RineWorld w, double x, double y, double z, float yaw, float pitch) {
        this.lastLocalStateWriteMs = System.currentTimeMillis();
        if (w != null) this.world = w;
        this.x = x; this.y = y; this.z = z;
        this.yaw = yaw; this.pitch = pitch;
        this.nmsPlayer.setPos(x, y, z);
        this.nmsPlayer.setYRot(yaw);
        this.nmsPlayer.setXRot(pitch);
    }

    public boolean teleport(Location loc) {
        if (loc == null) return false;
        this.lastLocalStateWriteMs = System.currentTimeMillis();
        if (loc.getWorld() != null) {
            this.world = RineServer.get().worldForDim(loc.getWorld().getName());
        }
        this.x = loc.getX(); this.y = loc.getY(); this.z = loc.getZ();
        this.yaw = loc.getYaw(); this.pitch = loc.getPitch();
        String dimKey = world.getDimKey();
        NativeBridge.pushAction(RineJson.action("teleport_full",
            "player", name, "dim", dimKey, "x", x, "y", y, "z", z, "yaw", yaw, "pitch", pitch));
        return true;
    }

    public void sendMessage(String message) {
        if (message == null) return;
        NativeBridge.pushAction(RineJson.action("message", "player", name, "text", message));
    }

    public void sendMessage(String... messages) {
        if (messages == null) return;
        for (String m : messages) {
            sendMessage(m);
        }
    }

    public void sendMessage(UUID sender, String message) {
        sendMessage(message);
    }

    public void sendMessage(UUID sender, String... messages) {
        sendMessage(messages);
    }

    public void sendMessage(Component message) {
        if (message == null) return;
        NativeBridge.pushAction(RineJson.action("message_component", "player", name, "text_json", RineJson.componentToJson(message)));
    }

    public void sendActionBar(Component message) {
        if (message == null) return;
        NativeBridge.pushAction(RineJson.action("send_action_bar", "player", name, "text_json", RineJson.componentToJson(message)));
    }

    public void showTitle(Title title) {
        if (title == null) return;
        NativeBridge.pushAction(RineJson.action("send_title",
            "player", name,
            "title_json", RineJson.componentToJson(title.title()),
            "subtitle_json", RineJson.componentToJson(title.subtitle()),
            "fade_in", 10, "stay", 70, "fade_out", 20));
    }

    public void sendTitle(String title, String subtitle, int fadeIn, int stay, int fadeOut) {
        NativeBridge.pushAction(RineJson.action("send_title",
            "player", name,
            "title_json", RineJson.componentToJson(Component.text(title == null ? "" : title)),
            "subtitle_json", RineJson.componentToJson(Component.text(subtitle == null ? "" : subtitle)),
            "fade_in", fadeIn, "stay", stay, "fade_out", fadeOut));
    }

    public double getHealth() { refreshStateIfStale(); return health; }
    public void setHealth(double health) {
        refreshStateIfStale();
        this.lastLocalStateWriteMs = System.currentTimeMillis();
        this.health = health;
        NativeBridge.pushAction(RineJson.action("set_player_health", "player", name, "health", (float) health, "food", foodLevel));
    }

    public int getFoodLevel() { refreshStateIfStale(); return foodLevel; }
    public void setFoodLevel(int level) {
        refreshStateIfStale();
        this.lastLocalStateWriteMs = System.currentTimeMillis();
        this.foodLevel = level;
        NativeBridge.pushAction(RineJson.action("set_player_health", "player", name, "health", (float) health, "food", level));
    }

    public GameMode getGameMode() { refreshStateIfStale(); return gameMode; }
    public void setGameModeLocal(GameMode mode) {
        if (mode == null) return;
        this.lastLocalStateWriteMs = System.currentTimeMillis();
        this.gameMode = mode;
    }
    public void setGameMode(GameMode mode) {
        if (mode == null) return;
        setGameModeLocal(mode);
        NativeBridge.pushAction(RineJson.action("set_game_mode", "player", name, "gamemode", mode.name().toLowerCase()));
    }

    private PermissibleBase permissible() {
        return ((CraftPlayer) bukkitPlayer).getPermissible();
    }

    public boolean isOp() { refreshStateIfStale(); return op; }
    public void setOp(boolean op) {
        this.op = op;
        permissible().recalculatePermissions();
    }

    public boolean isPermissionSet(String name) { return name != null && permissible().isPermissionSet(name); }
    public boolean isPermissionSet(Permission perm) { return perm != null && permissible().isPermissionSet(perm); }

    private static Boolean explicitAttachmentValue(PermissibleBase p, String permName) {
        if (permName == null) return null;
        for (PermissionAttachmentInfo info : p.getEffectivePermissions()) {
            if (info.getAttachment() != null && permName.equalsIgnoreCase(info.getPermission())) {
                return Boolean.valueOf(info.getValue());
            }
        }
        return null;
    }

    private static int defaultKind(PermissionDefault d) {
        if (d == null) return 0;
        return switch (d) {
            case TRUE -> 1;
            case FALSE -> 2;
            case OP -> 3;
            case NOT_OP -> 4;
        };
    }

    public boolean hasPermission(String permission) {
        if (permission == null) return false;
        refreshStateIfStale();
        PermissibleBase p = permissible();
        if (p.getClass() != PermissibleBase.class) return p.hasPermission(permission);
        Boolean attached = explicitAttachmentValue(p, permission);
        if (attached != null) return attached;
        Permission reg = org.bukkit.Bukkit.getPluginManager().getPermission(permission);
        return NativeBridge.hasPermissionWithDefault(
            name,
            op,
            reg != null ? defaultKind(reg.getDefault()) : 0,
            permission
        );
    }

    public boolean hasPermission(Permission perm) {
        if (perm == null) return false;
        refreshStateIfStale();
        PermissibleBase p = permissible();
        if (p.getClass() != PermissibleBase.class) return p.hasPermission(perm);
        Boolean attached = explicitAttachmentValue(p, perm.getName());
        if (attached != null) return attached;
        return NativeBridge.hasPermissionWithDefault(
            name,
            op,
            defaultKind(perm.getDefault()),
            perm.getName()
        );
    }

    public PermissionAttachment addAttachment(Plugin plugin, String perm, boolean value) {
        return permissible().addAttachment(plugin, perm, value);
    }
    public PermissionAttachment addAttachment(Plugin plugin) {
        return permissible().addAttachment(plugin);
    }
    public PermissionAttachment addAttachment(Plugin plugin, String perm, boolean value, int ticks) {
        return permissible().addAttachment(plugin, perm, value, ticks);
    }
    public PermissionAttachment addAttachment(Plugin plugin, int ticks) {
        return permissible().addAttachment(plugin, ticks);
    }
    public void removeAttachment(PermissionAttachment attachment) {
        permissible().removeAttachment(attachment);
    }
    public void recalculatePermissions() { permissible().recalculatePermissions(); }
    public Set<PermissionAttachmentInfo> getEffectivePermissions() { return permissible().getEffectivePermissions(); }

    public PersistentDataContainer getPersistentDataContainer() { return pdc.asBukkit(); }
    public Scoreboard getScoreboard() { return scoreboard; }
    public void setScoreboard(Scoreboard sb) { if (sb != null) this.scoreboard = sb; }
    public ItemStack getItemOnCursor() { return cursorItem; }
    public void setItemOnCursor(ItemStack item) { this.cursorItem = item; }
    public Vector getVelocity() { return velocity.clone(); }
    public void setVelocity(Vector v) {
        if (v == null) return;
        this.velocity = v.clone();
        NativeBridge.pushAction(RineJson.action("set_entity_velocity",
            "entity_id", nmsPlayer.getId(), "vx", v.getX(), "vy", v.getY(), "vz", v.getZ()));
    }
    public int getLevel() { return expLevel; }
    public void setLevel(int level) {
        this.expLevel = Math.max(0, level);
        NativeBridge.pushAction(RineJson.action("set_player_exp", "player", name, "level", expLevel, "progress", expProgress));
    }
    public float getExp() { return expProgress; }
    public void setExp(float exp) {
        this.expProgress = Math.max(0.0f, Math.min(1.0f, exp));
        NativeBridge.pushAction(RineJson.action("set_player_exp", "player", name, "level", expLevel, "progress", expProgress));
    }
    public boolean clearActivePotionEffects() {
        NativeBridge.pushAction(RineJson.action("clear_potion_effects", "player", name));
        return true;
    }

    public void kickPlayer(String message) {
        NativeBridge.pushAction(RineJson.action("kick", "player", name, "reason", message == null ? "" : message));
    }

    public void kick(Component message) {
        NativeBridge.pushAction(RineJson.action("kick", "player", name, "reason", RineJson.componentToPlain(message)));
    }

    public boolean performCommand(String command) {
        String line = command.startsWith("/") ? command : "/" + command;
        NativeBridge.pushAction(RineJson.action("run_command", "player", name, "line", line));
        return true;
    }

    public boolean addPotionEffect(PotionEffect effect) {
        if (effect == null) return false;
        NativeBridge.pushAction(RineJson.action("add_potion_effect",
            "player", name,
            "effect", effect.getType().getKey().toString(),
            "duration_ticks", effect.getDuration(),
            "amplifier", effect.getAmplifier(),
            "ambient", effect.isAmbient(),
            "particles", effect.hasParticles()));
        return true;
    }

    public PlayerInventory getInventory() { return inventory; }

    public static int bukkitToRustWindow0Slot(int bukkitSlot) {
        if (bukkitSlot >= 0 && bukkitSlot <= 8) return 36 + bukkitSlot;
        if (bukkitSlot >= 9 && bukkitSlot <= 35) return bukkitSlot;
        if (bukkitSlot == 36) return 8;
        if (bukkitSlot == 37) return 7;
        if (bukkitSlot == 38) return 6;
        if (bukkitSlot == 39) return 5;
        if (bukkitSlot == 40) return 45;
        return bukkitSlot;
    }

    public static int rustWindow0ToBukkitSlot(int rustSlot) {
        if (rustSlot >= 36 && rustSlot <= 44) return rustSlot - 36;
        if (rustSlot >= 9 && rustSlot <= 35) return rustSlot;
        if (rustSlot == 8) return 36;
        if (rustSlot == 7) return 37;
        if (rustSlot == 6) return 38;
        if (rustSlot == 5) return 39;
        if (rustSlot == 45) return 40;
        return -1;
    }

    private void pushInventorySlot(int bukkitSlot, ItemStack item) {
        int rustSlot = bukkitToRustWindow0Slot(bukkitSlot);
        String itemId = (item == null || item.isEmpty()) ? "minecraft:air" : "minecraft:" + item.getType().name().toLowerCase();
        int count = (item == null || item.isEmpty()) ? 0 : item.getAmount();
        String snbt = (item != null && !item.isEmpty() && item.hasItemMeta())
            ? RineServer.SimpleItemMeta.toComponentsSnbt(item.getItemMeta()) : null;
        if (snbt != null && !snbt.isEmpty()) {
            NativeBridge.pushAction(RineJson.action("set_inventory_slot_components",
                "player", name, "slot", rustSlot, "item", itemId, "count", count, "components_snbt", snbt));
        } else {
            NativeBridge.pushAction(RineJson.action("set_inventory_slot",
                "player", name, "slot", rustSlot, "item", itemId, "count", count));
        }
    }

    private void refreshInventoryIfStale() {
        long now = System.currentTimeMillis();
        if (now - lastInvSyncMs < 250L || now - lastInvWriteMs < 250L || !NativeBridge.isNativeReady()) return;
        lastInvSyncMs = now;
        try {
            com.google.gson.JsonObject res = RineJson.parseObject(
                NativeBridge.querySync(RineJson.query("player_inventory", "name", name))
            );
            if (!res.has("slots") || !res.get("slots").isJsonArray()) return;
            synchronized (slots) {
                if (System.currentTimeMillis() - lastInvWriteMs < 250L) return;
                ItemStack[] next = new ItemStack[slots.length];
                for (com.google.gson.JsonElement el : res.getAsJsonArray("slots")) {
                    if (!el.isJsonArray() || el.getAsJsonArray().size() < 3) continue;
                    int rustSlot = el.getAsJsonArray().get(0).getAsInt();
                    String itemId = el.getAsJsonArray().get(1).getAsString();
                    int count = el.getAsJsonArray().get(2).getAsInt();
                    int bukkitSlot = rustWindow0ToBukkitSlot(rustSlot);
                    if (bukkitSlot >= 0 && bukkitSlot < next.length && count > 0) {
                        Material m = RineWorld.materialFromState(itemId);
                        if (m != Material.AIR && m.isItem()) {
                            ItemStack prev = slots[bukkitSlot];
                            if (prev != null && !prev.isEmpty() && prev.getType() == m) {
                                ItemStack kept = prev.clone();
                                kept.setAmount(count);
                                next[bukkitSlot] = kept;
                            } else {
                                next[bukkitSlot] = new ItemStack(m, count);
                            }
                        }
                    }
                }
                System.arraycopy(next, 0, slots, 0, slots.length);
            }
        } catch (Throwable ignored) {}
    }

    public final class InvDelegate {
        public int getSize() { return slots.length; }
        public int getMaxStackSize() { return 64; }
        public InventoryType getType() { return InventoryType.PLAYER; }
        public org.bukkit.entity.HumanEntity getHolder() { return bukkitPlayer; }
        public ItemStack getItem(int index) {
            refreshInventoryIfStale();
            synchronized (slots) {
                return index >= 0 && index < slots.length ? slots[index] : null;
            }
        }
        public void setItem(int index, ItemStack item) {
            if (index < 0 || index >= slots.length) return;
            ItemStack stored = (item == null || item.isEmpty()) ? null : item;
            synchronized (slots) {
                lastInvWriteMs = System.currentTimeMillis();
                slots[index] = stored;
            }
            pushInventorySlot(index, stored);
        }
        public void setItem(EquipmentSlot slot, ItemStack item) {
            if (slot == null) return;
            switch (slot) {
                case HAND -> setItemInMainHand(item);
                case OFF_HAND -> setItemInOffHand(item);
                case FEET -> setBoots(item);
                case LEGS -> setLeggings(item);
                case CHEST -> setChestplate(item);
                case HEAD -> setHelmet(item);
                default -> {}
            }
        }
        public ItemStack getItem(EquipmentSlot slot) {
            if (slot == null) return null;
            return switch (slot) {
                case HAND -> getItemInMainHand();
                case OFF_HAND -> getItemInOffHand();
                case FEET -> getBoots();
                case LEGS -> getLeggings();
                case CHEST -> getChestplate();
                case HEAD -> getHelmet();
                default -> null;
            };
        }
        public ItemStack[] getContents() {
            refreshInventoryIfStale();
            synchronized (slots) {
                return slots.clone();
            }
        }
        public void setContents(ItemStack[] items) {
            if (items == null) return;
            for (int i = 0; i < slots.length && i < items.length; i++) setItem(i, items[i]);
        }
        public ItemStack[] getStorageContents() {
            refreshInventoryIfStale();
            ItemStack[] out = new ItemStack[36];
            synchronized (slots) {
                System.arraycopy(slots, 0, out, 0, 36);
            }
            return out;
        }
        public void setStorageContents(ItemStack[] items) {
            if (items == null) return;
            for (int i = 0; i < 36 && i < items.length; i++) setItem(i, items[i]);
        }
        public ItemStack[] getArmorContents() {
            refreshInventoryIfStale();
            synchronized (slots) {
                return new ItemStack[]{slots[36], slots[37], slots[38], slots[39]};
            }
        }
        public void setArmorContents(ItemStack[] armor) {
            if (armor == null) return;
            for (int i = 0; i < 4 && i < armor.length; i++) setItem(36 + i, armor[i]);
        }
        public ItemStack[] getExtraContents() {
            refreshInventoryIfStale();
            synchronized (slots) {
                return new ItemStack[]{slots[40]};
            }
        }
        public void setExtraContents(ItemStack[] extra) {
            if (extra != null && extra.length > 0) setItem(40, extra[0]);
        }
        public ItemStack getBoots() { return getItem(36); }
        public void setBoots(ItemStack item) { setItem(36, item); }
        public ItemStack getLeggings() { return getItem(37); }
        public void setLeggings(ItemStack item) { setItem(37, item); }
        public ItemStack getChestplate() { return getItem(38); }
        public void setChestplate(ItemStack item) { setItem(38, item); }
        public ItemStack getHelmet() { return getItem(39); }
        public void setHelmet(ItemStack item) { setItem(39, item); }
        public ItemStack getItemInOffHand() { return getItem(40); }
        public void setItemInOffHand(ItemStack item) { setItem(40, item); }
        public int getHeldItemSlot() { return heldItemSlot; }
        public void setHeldItemSlot(int slot) { if (slot >= 0 && slot < 9) heldItemSlot = slot; }
        public ItemStack getItemInMainHand() { return getItem(heldItemSlot); }
        public void setItemInMainHand(ItemStack item) { setItem(heldItemSlot, item); }
        public ItemStack getItemInHand() { return getItemInMainHand(); }
        public void setItemInHand(ItemStack item) { setItemInMainHand(item); }
        public HashMap<Integer, ItemStack> addItem(ItemStack... items) {
            HashMap<Integer, ItemStack> leftover = new HashMap<>();
            if (items == null || items.length == 0) return leftover;
            refreshInventoryIfStale();
            synchronized (slots) {
                lastInvWriteMs = System.currentTimeMillis();
                for (int idx = 0; idx < items.length; idx++) {
                    ItemStack it = items[idx];
                    if (it == null || it.isEmpty()) continue;
                    int remaining = it.getAmount();
                    int maxStack = Math.max(1, it.getMaxStackSize());
                    for (int i = 0; i < 36 && remaining > 0; i++) {
                        ItemStack existing = slots[i];
                        if (existing != null && !existing.isEmpty() && existing.isSimilar(it) && existing.getAmount() < maxStack) {
                            int add = Math.min(remaining, maxStack - existing.getAmount());
                            existing.setAmount(existing.getAmount() + add);
                            remaining -= add;
                        }
                    }
                    for (int i = 0; i < 36 && remaining > 0; i++) {
                        if (slots[i] == null || slots[i].isEmpty()) {
                            int put = Math.min(remaining, maxStack);
                            ItemStack stack = it.clone();
                            stack.setAmount(put);
                            slots[i] = stack;
                            remaining -= put;
                        }
                    }
                    int added = it.getAmount() - remaining;
                    if (added > 0) {
                        String itemId = "minecraft:" + it.getType().name().toLowerCase();
                        String snbt = it.hasItemMeta() ? RineServer.SimpleItemMeta.toComponentsSnbt(it.getItemMeta()) : null;
                        if (snbt != null && !snbt.isEmpty()) {
                            NativeBridge.pushAction(RineJson.action("give_with_components",
                                "player", name, "item", itemId, "count", added, "components_snbt", snbt));
                        } else {
                            NativeBridge.pushAction(RineJson.action("give",
                                "player", name, "item", itemId, "count", added));
                        }
                    }
                    if (remaining > 0) {
                        ItemStack rem = it.clone();
                        rem.setAmount(remaining);
                        leftover.put(idx, rem);
                    }
                }
            }
            return leftover;
        }
        public int firstEmpty() {
            ItemStack[] storage = getStorageContents();
            for (int i = 0; i < storage.length; i++) {
                if (storage[i] == null || storage[i].isEmpty()) return i;
            }
            return -1;
        }
        public boolean isEmpty() {
            for (ItemStack s : getContents()) {
                if (s != null && !s.isEmpty()) return false;
            }
            return true;
        }
        public boolean contains(Material material) {
            return material != null && first(material) >= 0;
        }
        public boolean contains(ItemStack item) {
            return item != null && first(item) >= 0;
        }
        public boolean contains(Material material, int amount) {
            if (material == null) return false;
            if (amount <= 0) return true;
            int total = 0;
            for (ItemStack s : getStorageContents()) {
                if (s != null && s.getType() == material) {
                    total += s.getAmount();
                    if (total >= amount) return true;
                }
            }
            return false;
        }
        public boolean contains(ItemStack item, int amount) {
            if (item == null) return false;
            if (amount <= 0) return true;
            int count = 0;
            for (ItemStack s : getStorageContents()) {
                if (s != null && s.equals(item)) {
                    count++;
                    if (count >= amount) return true;
                }
            }
            return false;
        }
        public boolean containsAtLeast(ItemStack item, int amount) {
            if (item == null) return false;
            if (amount <= 0) return true;
            int total = 0;
            for (ItemStack s : getStorageContents()) {
                if (s != null && s.isSimilar(item)) {
                    total += s.getAmount();
                    if (total >= amount) return true;
                }
            }
            return false;
        }
        public int first(Material material) {
            if (material == null) return -1;
            ItemStack[] storage = getStorageContents();
            for (int i = 0; i < storage.length; i++) {
                if (storage[i] != null && storage[i].getType() == material) return i;
            }
            return -1;
        }
        public int first(ItemStack item) {
            if (item == null) return -1;
            ItemStack[] storage = getStorageContents();
            for (int i = 0; i < storage.length; i++) {
                if (storage[i] != null && storage[i].isSimilar(item)) return i;
            }
            return -1;
        }
        public HashMap<Integer, ? extends ItemStack> all(Material material) {
            HashMap<Integer, ItemStack> out = new HashMap<>();
            if (material == null) return out;
            ItemStack[] storage = getStorageContents();
            for (int i = 0; i < storage.length; i++) {
                if (storage[i] != null && storage[i].getType() == material) out.put(i, storage[i]);
            }
            return out;
        }
        public HashMap<Integer, ? extends ItemStack> all(ItemStack item) {
            HashMap<Integer, ItemStack> out = new HashMap<>();
            if (item == null) return out;
            ItemStack[] storage = getStorageContents();
            for (int i = 0; i < storage.length; i++) {
                if (storage[i] != null && storage[i].equals(item)) out.put(i, storage[i]);
            }
            return out;
        }
        public void remove(Material material) {
            if (material == null) return;
            ItemStack[] storage = getStorageContents();
            for (int i = 0; i < storage.length; i++) {
                if (storage[i] != null && storage[i].getType() == material) setItem(i, null);
            }
        }
        public void remove(ItemStack item) {
            if (item == null) return;
            ItemStack[] storage = getStorageContents();
            for (int i = 0; i < storage.length; i++) {
                if (storage[i] != null && storage[i].equals(item)) setItem(i, null);
            }
        }
        public HashMap<Integer, ItemStack> removeItem(ItemStack... items) {
            return removeItemInRange(36, items);
        }
        public HashMap<Integer, ItemStack> removeItemAnySlot(ItemStack... items) {
            return removeItemInRange(slots.length, items);
        }
        private HashMap<Integer, ItemStack> removeItemInRange(int limit, ItemStack... items) {
            HashMap<Integer, ItemStack> notRemoved = new HashMap<>();
            if (items == null || items.length == 0) return notRemoved;
            ItemStack[] snap = getContents();
            int len = Math.min(limit, snap.length);
            for (int idx = 0; idx < items.length; idx++) {
                ItemStack req = items[idx];
                if (req == null || req.isEmpty()) continue;
                int toRemove = req.getAmount();
                for (int i = 0; i < len && toRemove > 0; i++) {
                    ItemStack slot = snap[i];
                    if (slot != null && !slot.isEmpty() && slot.isSimilar(req)) {
                        int take = Math.min(toRemove, slot.getAmount());
                        int left = slot.getAmount() - take;
                        toRemove -= take;
                        if (left <= 0) {
                            snap[i] = null;
                            setItem(i, null);
                        } else {
                            ItemStack updated = slot.clone();
                            updated.setAmount(left);
                            snap[i] = updated;
                            setItem(i, updated);
                        }
                    }
                }
                if (toRemove > 0) {
                    ItemStack rem = req.clone();
                    rem.setAmount(toRemove);
                    notRemoved.put(idx, rem);
                }
            }
            return notRemoved;
        }
        public void clear(int index) {
            setItem(index, null);
        }
        public void clear() {
            synchronized (slots) {
                lastInvWriteMs = System.currentTimeMillis();
                java.util.Arrays.fill(slots, null);
            }
            NativeBridge.pushAction(RineJson.action("clear_inventory", "player", name));
        }
        public ListIterator<ItemStack> iterator() {
            return Arrays.asList(getContents()).listIterator();
        }
        public ListIterator<ItemStack> iterator(int index) {
            return Arrays.asList(getContents()).listIterator(index);
        }
    }
}
