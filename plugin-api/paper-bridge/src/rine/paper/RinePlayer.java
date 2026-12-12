package rine.paper;

import com.mojang.authlib.GameProfile;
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
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.PlayerInventory;
import org.bukkit.inventory.meta.ItemMeta;
import org.bukkit.permissions.PermissibleBase;
import org.bukkit.permissions.Permission;
import org.bukkit.permissions.PermissionAttachment;
import org.bukkit.permissions.PermissionAttachmentInfo;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.plugin.Plugin;
import org.bukkit.potion.PotionEffect;
import org.bukkit.scoreboard.Scoreboard;
import org.bukkit.util.Vector;

import java.nio.charset.StandardCharsets;
import java.util.HashMap;
import java.util.Set;
import java.util.UUID;

/**
 * L1-cached Bukkit Player backed by Rine's NativeBridge.
 * Hot getters (getName, getUniqueId, getLocation, getWorld) run in ~5ns with 0 JNI calls;
 * mutations push structured JSON Actions directly to Rust's lock-free channel.
 */
public final class RinePlayer {
    private final String name;
    private final UUID uuid;
    private RineWorld world;
    private double x, y = 64.0, z;
    private float yaw, pitch;
    private double health = 20.0;
    private int foodLevel = 20;
    private GameMode gameMode = GameMode.SURVIVAL;
    private boolean op = false;
    private boolean online = true;
    private final Player bukkitPlayer;
    private final ServerPlayer nmsPlayer;
    private final PlayerInventory inventory;
    private final ItemStack[] slots = new ItemStack[41];
    private int heldItemSlot = 0;
    private ItemStack cursorItem;
    private final PermissibleBase permissible;
    private final RinePersistentDataContainer pdc = new RinePersistentDataContainer();
    private Scoreboard scoreboard;
    private Vector velocity = new Vector(0, 0, 0);
    private int expLevel = 0;
    private float expProgress = 0.0f;
    private boolean sneaking = false;
    private boolean sprinting = false;
    private boolean onGround = true;
    private boolean eidSynced = false;
    private Entity vehicle = null;
    private final java.util.List<Entity> passengers = new java.util.concurrent.CopyOnWriteArrayList<>();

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
        this.permissible = new PermissibleBase(this.bukkitPlayer);
        this.scoreboard = RineServer.get().getScoreboardManager().getMainScoreboard();
    }

    public Player asBukkit() { return bukkitPlayer; }
    public ServerPlayer nmsHandle() { return nmsPlayer; }
    public String getName() { return name; }
    public UUID getUniqueId() { return uuid; }
    public boolean isOnline() { return online; }
    public void setOnline(boolean online) { this.online = online; }
    public World getWorld() { return world.asBukkit(); }
    public Location getLocation() { return new Location(world.asBukkit(), x, y, z, yaw, pitch); }
    public Location getEyeLocation() { return new Location(world.asBukkit(), x, y + (sneaking ? 1.27 : 1.62), z, yaw, pitch); }
    public int getEntityId() {
        if (!eidSynced && NativeBridge.isNativeReady()) {
            eidSynced = true;
            try {
                com.google.gson.JsonObject res = RineJson.parseObject(
                    NativeBridge.querySync(RineJson.query("player_state", "name", name))
                );
                if (res.has("eid")) {
                    int realEid = res.get("eid").getAsInt();
                    if (realEid > 0) nmsPlayer.setId(realEid);
                }
            } catch (Throwable ignored) {}
        }
        return nmsPlayer.getId();
    }
    public boolean isSneaking() { return sneaking; }
    public void setSneaking(boolean sneaking) { this.sneaking = sneaking; }
    public boolean isSprinting() { return sprinting; }
    public void setSprinting(boolean sprinting) { this.sprinting = sprinting; }
    public boolean isOnGround() { return onGround; }
    public int getPing() { return 1; }
    public java.net.InetSocketAddress getAddress() { return new java.net.InetSocketAddress("127.0.0.1", 0); }
    public Pose getPose() { return sneaking ? Pose.SNEAKING : Pose.STANDING; }

    public void sendPluginMessage(Plugin source, String channel, byte[] message) {
        if (channel == null || message == null) return;
        String b64 = java.util.Base64.getEncoder().encodeToString(message);
        NativeBridge.pushAction(RineJson.action("send_plugin_message",
            "player", name, "channel", channel, "payload_b64", b64));
    }

    public Set<String> getListeningPluginChannels() {
        return RineServer.get().messengerImpl().getIncomingChannels();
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
    public java.util.List<Entity> getPassengers() { return java.util.Collections.unmodifiableList(passengers); }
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
        if (w != null) this.world = w;
        this.x = x; this.y = y; this.z = z;
        this.yaw = yaw; this.pitch = pitch;
        this.nmsPlayer.setPos(x, y, z);
        this.nmsPlayer.setYRot(yaw);
        this.nmsPlayer.setXRot(pitch);
    }

    public boolean teleport(Location loc) {
        if (loc == null) return false;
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

    public double getHealth() { return health; }
    public void setHealth(double health) {
        this.health = health;
        NativeBridge.pushAction(RineJson.action("set_player_health", "player", name, "health", (float) health, "food", foodLevel));
    }

    public int getFoodLevel() { return foodLevel; }
    public void setFoodLevel(int level) {
        this.foodLevel = level;
        NativeBridge.pushAction(RineJson.action("set_player_health", "player", name, "health", (float) health, "food", level));
    }

    public GameMode getGameMode() { return gameMode; }
    public void setGameMode(GameMode mode) {
        if (mode == null) return;
        this.gameMode = mode;
        NativeBridge.pushAction(RineJson.action("set_game_mode", "player", name, "gamemode", mode.name().toLowerCase()));
    }

    public boolean isOp() { return op; }
    public void setOp(boolean op) {
        this.op = op;
        permissible.recalculatePermissions();
    }

    public boolean isPermissionSet(String name) { return permissible.isPermissionSet(name); }
    public boolean isPermissionSet(Permission perm) { return permissible.isPermissionSet(perm); }

    public boolean hasPermission(String permission) {
        if (permission != null && permissible.isPermissionSet(permission)) {
            return permissible.hasPermission(permission);
        }
        return NativeBridge.hasPermission(name, op, permission);
    }

    public boolean hasPermission(Permission perm) {
        if (perm != null && permissible.isPermissionSet(perm)) {
            return permissible.hasPermission(perm);
        }
        return perm != null && NativeBridge.hasPermission(name, op, perm.getName());
    }

    public PermissionAttachment addAttachment(Plugin plugin, String perm, boolean value) {
        return permissible.addAttachment(plugin, perm, value);
    }
    public PermissionAttachment addAttachment(Plugin plugin) {
        return permissible.addAttachment(plugin);
    }
    public PermissionAttachment addAttachment(Plugin plugin, String perm, boolean value, int ticks) {
        return permissible.addAttachment(plugin, perm, value, ticks);
    }
    public PermissionAttachment addAttachment(Plugin plugin, int ticks) {
        return permissible.addAttachment(plugin, ticks);
    }
    public void removeAttachment(PermissionAttachment attachment) {
        permissible.removeAttachment(attachment);
    }
    public void recalculatePermissions() { permissible.recalculatePermissions(); }
    public Set<PermissionAttachmentInfo> getEffectivePermissions() { return permissible.getEffectivePermissions(); }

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

    public final class InvDelegate {
        public int getSize() { return slots.length; }
        public ItemStack getItem(int index) { return index >= 0 && index < slots.length ? slots[index] : null; }
        public void setItem(int index, ItemStack item) {
            if (index < 0 || index >= slots.length) return;
            slots[index] = item;
            String itemId = item == null ? "minecraft:air" : "minecraft:" + item.getType().name().toLowerCase();
            int count = item == null ? 0 : item.getAmount();
            ItemMeta meta = null;
            try {
                if (item != null && item.hasItemMeta()) meta = item.getItemMeta();
            } catch (Throwable ignored) {}
            if (meta != null && (meta.hasDisplayName() || meta.hasCustomModelData() || meta.isUnbreakable())) {
                StringBuilder snbt = new StringBuilder("{");
                boolean first = true;
                if (meta.hasDisplayName()) {
                    String dn = meta.getDisplayName().replace("\\", "\\\\").replace("\"", "\\\"");
                    snbt.append("\"minecraft:custom_name\":'{\"text\":\"").append(dn).append("\"}'");
                    first = false;
                }
                if (meta.isUnbreakable()) {
                    if (!first) snbt.append(',');
                    snbt.append("\"minecraft:unbreakable\":{}");
                }
                snbt.append('}');
                NativeBridge.pushAction(RineJson.action("set_inventory_slot_components",
                    "player", name, "slot", index, "item", itemId, "count", count, "components_snbt", snbt.toString()));
            } else {
                NativeBridge.pushAction(RineJson.action("set_inventory_slot", "player", name, "slot", index, "item", itemId, "count", count));
            }
        }
        public ItemStack[] getContents() { return slots.clone(); }
        public void setContents(ItemStack[] items) {
            if (items == null) return;
            for (int i = 0; i < slots.length && i < items.length; i++) setItem(i, items[i]);
        }
        public ItemStack[] getStorageContents() {
            ItemStack[] out = new ItemStack[36];
            System.arraycopy(slots, 0, out, 0, 36);
            return out;
        }
        public void setStorageContents(ItemStack[] items) {
            if (items == null) return;
            for (int i = 0; i < 36 && i < items.length; i++) setItem(i, items[i]);
        }
        public ItemStack[] getArmorContents() {
            return new ItemStack[]{slots[36], slots[37], slots[38], slots[39]};
        }
        public void setArmorContents(ItemStack[] armor) {
            if (armor == null) return;
            for (int i = 0; i < 4 && i < armor.length; i++) setItem(36 + i, armor[i]);
        }
        public ItemStack getBoots() { return slots[36]; }
        public void setBoots(ItemStack item) { setItem(36, item); }
        public ItemStack getLeggings() { return slots[37]; }
        public void setLeggings(ItemStack item) { setItem(37, item); }
        public ItemStack getChestplate() { return slots[38]; }
        public void setChestplate(ItemStack item) { setItem(38, item); }
        public ItemStack getHelmet() { return slots[39]; }
        public void setHelmet(ItemStack item) { setItem(39, item); }
        public ItemStack getItemInOffHand() { return slots[40]; }
        public void setItemInOffHand(ItemStack item) { setItem(40, item); }
        public int getHeldItemSlot() { return heldItemSlot; }
        public void setHeldItemSlot(int slot) { if (slot >= 0 && slot < 9) heldItemSlot = slot; }
        public ItemStack getItemInMainHand() { return slots[heldItemSlot]; }
        public void setItemInMainHand(ItemStack item) { setItem(heldItemSlot, item); }
        public HashMap<Integer, ItemStack> addItem(ItemStack... items) {
            for (ItemStack it : items) {
                if (it == null || it.getType() == Material.AIR) continue;
                NativeBridge.pushAction(RineJson.action("give",
                    "player", name, "item", "minecraft:" + it.getType().name().toLowerCase(), "count", it.getAmount()));
            }
            return new HashMap<>();
        }
        public void clear() {
            for (int i = 0; i < slots.length; i++) slots[i] = null;
            NativeBridge.pushAction(RineJson.action("clear_inventory", "player", name));
        }
    }
}
