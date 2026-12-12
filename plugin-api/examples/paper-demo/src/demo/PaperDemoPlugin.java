package demo;

import io.papermc.paper.event.player.AsyncChatEvent;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.minimessage.MiniMessage;
import net.kyori.adventure.text.serializer.plain.PlainTextComponentSerializer;
import org.bukkit.Bukkit;
import org.bukkit.ChunkSnapshot;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.OfflinePlayer;
import org.bukkit.World;
import org.bukkit.Tag;
import org.bukkit.block.Biome;
import org.bukkit.block.Block;
import org.bukkit.block.data.BlockData;
import org.bukkit.boss.BarColor;
import org.bukkit.boss.BarStyle;
import org.bukkit.boss.BossBar;
import org.bukkit.command.Command;
import org.bukkit.command.CommandExecutor;
import org.bukkit.command.CommandSender;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Monster;
import org.bukkit.entity.Player;
import org.bukkit.entity.Projectile;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.entity.EntityDamageByEntityEvent;
import org.bukkit.event.entity.EntityExplodeEvent;
import org.bukkit.event.player.AsyncPlayerPreLoginEvent;
import org.bukkit.event.player.PlayerInteractEntityEvent;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.event.player.PlayerTeleportEvent;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.ItemMeta;
import org.bukkit.persistence.PersistentDataType;
import org.bukkit.plugin.ServicePriority;
import org.bukkit.plugin.java.JavaPlugin;
import org.bukkit.potion.PotionEffectType;
import org.bukkit.scoreboard.Objective;
import org.bukkit.scoreboard.Scoreboard;
import org.bukkit.scoreboard.Team;

/** Realistic Paper 26.3 plugin exercising MiniMessage, YamlConfiguration, ServicesManager, Scheduler, Commands, Events & NativeBridge. */
public final class PaperDemoPlugin extends JavaPlugin implements Listener, CommandExecutor {
    public interface DemoEconomy {
        int balance(String player);
    }

    @Override
    public void onEnable() {
        saveDefaultConfig();
        getServer().getPluginManager().registerEvents(this, this);
        if (getCommand("demo") != null) {
            getCommand("demo").setExecutor(this);
        }
        // Vault-style ServicesManager registration
        getServer().getServicesManager().register(DemoEconomy.class, name -> 500, this, ServicePriority.Normal);
        // VoiceChat / Bungee Messenger channel registration
        getServer().getMessenger().registerOutgoingPluginChannel(this, "voicechat:secret");
        getServer().getMessenger().registerIncomingPluginChannel(this, "voicechat:secret", (channel, player, msg) -> {
            player.sendPluginMessage(this, channel, msg);
        });
        // Exercise SLF4J, registries, tags, ItemStack/ItemMeta, Paper schedulers & Inventory APIs
        getSLF4JLogger().info("PaperDemo enabled: sharp={}, speed={}, oakLogTagged={}",
            Enchantment.SHARPNESS.getKey(), PotionEffectType.SPEED.getKey(), Tag.LOGS.isTagged(Material.OAK_LOG));
        ItemStack empty = ItemStack.empty();
        ItemStack diamond = new ItemStack(Material.DIAMOND);
        ItemMeta diamondMeta = diamond.getItemMeta();
        if (diamondMeta != null) {
            diamondMeta.displayName(Component.text("Shiny Diamond"));
            diamond.setItemMeta(diamondMeta);
        }
        Bukkit.getGlobalRegionScheduler().run(this, task -> {
            if (!empty.isEmpty()) {
                getSLF4JLogger().warn("Expected empty ItemStack");
            }
        });
        Bukkit.getAsyncScheduler().runNow(this, task ->
            getSLF4JLogger().debug("AsyncScheduler task executed for {}", getName()));
        Inventory startupGui = Bukkit.createInventory(null, 9, Component.text("StartupGUI"));
        startupGui.setItem(0, diamond);
    }

    @EventHandler
    public void onSneak(org.bukkit.event.player.PlayerToggleSneakEvent event) {
        if (event.isSneaking() && event.getPlayer().isInsideVehicle()) {
            event.getPlayer().leaveVehicle();
        }
    }

    @EventHandler
    public void onJoin(PlayerJoinEvent event) {
        String cfgMsg = getConfig().getString("greeting", "Welcome!");
        Component comp = MiniMessage.miniMessage().deserialize("<gold>" + cfgMsg + " " + event.getPlayer().getName() + "</gold>");
        Bukkit.broadcast(comp);
    }

    @EventHandler
    public void onBreak(BlockBreakEvent event) {
        if (event.getBlock().getType() == Material.DIAMOND_ORE) {
            event.setCancelled(true);
        }
    }

    @EventHandler
    public void onAsyncChat(AsyncChatEvent event) {
        String plain = PlainTextComponentSerializer.plainText().serialize(event.message());
        if (plain.contains("forbidden_chat")) {
            event.setCancelled(true);
        }
    }

    @EventHandler
    public void onPreLogin(AsyncPlayerPreLoginEvent event) {
        if ("BannedBot".equals(event.getName())) {
            event.disallow(AsyncPlayerPreLoginEvent.Result.KICK_BANNED, Component.text("banned"));
        }
    }

    @EventHandler
    public void onInteractEntity(PlayerInteractEntityEvent event) {
        if (event.getRightClicked().getType() == EntityType.VILLAGER) {
            event.setCancelled(true);
        }
    }

    @EventHandler
    public void onDamageByEntity(EntityDamageByEntityEvent event) {
        if (event.getEntity() instanceof Monster && event.getDamage() > 50.0) {
            event.setCancelled(true);
        }
    }

    @EventHandler
    public void onTeleport(PlayerTeleportEvent event) {
        if (event.getTo() != null && event.getTo().getY() < -100.0) {
            event.setCancelled(true);
        }
    }

    @EventHandler
    public void onEntityExplode(EntityExplodeEvent event) {
        if (event.getLocation().getBlockX() == 999) {
            event.setCancelled(true);
        }
    }

    @Override
    public boolean onCommand(CommandSender sender, Command command, String label, String[] args) {
        DemoEconomy eco = getServer().getServicesManager().load(DemoEconomy.class);
        int bal = eco != null ? eco.balance(sender.getName()) : -1;
        World w = getServer().getWorld("world");
        World nether = getServer().getWorld("world_nether");
        Block b = w.getBlockAt(0, 64, 0);
        if (sender instanceof Player p) {
            // Exercise Milestone 5B Core APIs
            OfflinePlayer off = Bukkit.getOfflinePlayer("OfflineSteve");
            p.addAttachment(this, "demo.vip", true);
            boolean vip = p.hasPermission("demo.vip");
            BlockData bd = Bukkit.createBlockData("minecraft:oak_stairs[facing=north]");
            NamespacedKey pdcKey = new NamespacedKey(this, "rank");
            p.getPersistentDataContainer().set(pdcKey, PersistentDataType.STRING, "gold");
            String pdcVal = p.getPersistentDataContainer().get(pdcKey, PersistentDataType.STRING);
            p.getInventory().setHelmet(new ItemStack(Material.DIAMOND_HELMET, 1));
            p.getInventory().setItemInOffHand(new ItemStack(Material.SHIELD, 1));
            p.setItemOnCursor(new ItemStack(Material.STICK, 1));
            boolean invOk = p.getInventory().getHelmet().getType() == Material.DIAMOND_HELMET
                && p.getInventory().getItemInOffHand().getType() == Material.SHIELD
                && p.getItemOnCursor().getType() == Material.STICK;
            Scoreboard sb = Bukkit.getScoreboardManager().getNewScoreboard();
            Objective obj = sb.registerNewObjective("pts", "dummy", "Points");
            obj.getScore(p.getName()).setScore(42);
            Team team = sb.registerNewTeam("red");
            team.addEntry(p.getName());
            boolean sbOk = obj.getScore(p.getName()).getScore() == 42 && team.hasEntry(p.getName());
            BossBar bar = Bukkit.createBossBar("DemoBoss", BarColor.PURPLE, BarStyle.SOLID);
            bar.addPlayer(p);
            ChunkSnapshot snap = w.getChunkAt(0, 0).getChunkSnapshot();
            boolean worldOk = w.getMinHeight() == -64 && w.getMaxHeight() == 320
                && w.getBiome(0, 64, 0) == Biome.PLAINS
                && nether.getMinHeight() == 0 && nether.getBiome(0, 64, 0) == Biome.NETHER_WASTES
                && snap != null && "world".equals(snap.getWorldName());
            boolean entOk = w.spawnEntity(new Location(w, 1, 64, 1), EntityType.ZOMBIE) instanceof Monster
                && w.spawnEntity(new Location(w, 1, 64, 1), EntityType.ARROW) instanceof Projectile;
            org.bukkit.entity.Entity seat = w.spawnEntity(new Location(w, 2, 64, 2), EntityType.ARMOR_STAND);
            seat.setGravity(false);
            seat.setInvisible(true);
            seat.addPassenger(p);
            boolean gsitOk = seat.getEntityId() < 0
                && bd instanceof org.bukkit.block.data.type.Stairs st
                && st.getFacing() == org.bukkit.block.BlockFace.NORTH
                && p.isInsideVehicle()
                && Bukkit.getVersion().contains("(MC: 26.3)");
            boolean ok5b = off != null && !off.isOnline() && vip
                && bd.getMaterial() == Material.OAK_STAIRS
                && "gold".equals(pdcVal) && invOk && sbOk && worldOk && entOk && gsitOk;
            ItemStack emptyStack = ItemStack.empty();
            ItemStack enchantedSword = new ItemStack(Material.DIAMOND_SWORD, 1);
            enchantedSword.addUnsafeEnchantment(Enchantment.SHARPNESS, 5);
            ItemMeta swordMeta = enchantedSword.getItemMeta();
            Inventory gui = Bukkit.createInventory(p, 9, Component.text("DemoGUI"));
            gui.setItem(0, enchantedSword);
            boolean bridgeOk = emptyStack.isEmpty()
                && swordMeta != null
                && Enchantment.SHARPNESS.getKey().getKey().equals("sharpness")
                && PotionEffectType.SPEED.getKey().getKey().equals("speed")
                && Tag.LOGS.isTagged(Material.OAK_LOG)
                && Bukkit.getGlobalRegionScheduler() != null
                && Bukkit.getAsyncScheduler() != null
                && getSLF4JLogger() != null
                && gui.getSize() == 9
                && gui.getItem(0) != null;
            p.sendMessage(Component.text("Balance=" + bal + ", Block=" + b.getType().name() + ", API5B=" + ok5b + ", Bridge=" + bridgeOk));
        }
        getServer().getScheduler().runTaskLater(this, () ->
            Bukkit.broadcast(Component.text("ScheduledTaskRan")), 1L);
        return true;
    }
}
