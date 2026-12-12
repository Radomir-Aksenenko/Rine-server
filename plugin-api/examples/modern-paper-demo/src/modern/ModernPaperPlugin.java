package modern;

import io.papermc.paper.command.brigadier.BasicCommand;
import io.papermc.paper.command.brigadier.CommandSourceStack;
import io.papermc.paper.plugin.lifecycle.event.types.LifecycleEvents;
import io.papermc.paper.registry.RegistryAccess;
import io.papermc.paper.registry.RegistryKey;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.serializer.plain.PlainTextComponentSerializer;
import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.Tag;
import org.bukkit.command.CommandSender;
import org.bukkit.command.ConsoleCommandSender;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.entity.Player;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.inventory.InventoryClickEvent;
import org.bukkit.event.inventory.InventoryCloseEvent;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.event.player.PlayerLoginEvent;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryView;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.ItemMeta;
import org.bukkit.permissions.PermissibleBase;
import org.bukkit.plugin.java.JavaPlugin;
import org.bukkit.potion.PotionEffectType;
import org.bukkit.scoreboard.Scoreboard;
import org.bukkit.scoreboard.Team;

import java.lang.reflect.Field;
import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;

/** Modern paper-plugin.yml example exercising LifecycleEvents, Folia schedulers, LuckPerms reflection, virtual GUI, teams, and voice metadata. */
public final class ModernPaperPlugin extends JavaPlugin implements Listener {
    private volatile boolean classProbeOk = false;
    private volatile boolean registriesOk = false;
    private volatile boolean permOk = false;
    private volatile boolean win0Ok = false;
    private volatile boolean depLoadedOk = false;
    private volatile boolean aliasOk = false;
    private volatile Player loginPlayer;
    private volatile Object loginPerm;
    private volatile String closedGuiATitle = "";
    private volatile String closedGuiAReason = "";
    private final AtomicBoolean globalTaskRan = new AtomicBoolean(false);
    private final AtomicBoolean asyncTaskRan = new AtomicBoolean(false);

    @Override
    public void onEnable() {
        getServer().getPluginManager().registerEvents(this, this);

        this.depLoadedOk = Bukkit.getPluginManager().isPluginEnabled("PaperDemo");
        this.aliasOk = Bukkit.getPluginManager().getPlugin("ModernAlias") == this;

        boolean probeCaught = false;
        try {
            Class.forName("com.nonexistent.ProbeFromModern");
        } catch (ClassNotFoundException expected) {
            probeCaught = true;
        }
        this.classProbeOk = probeCaught;

        ItemStack typedHelmet = org.bukkit.inventory.ItemType.DIAMOND_HELMET.createItemStack(m -> {
            if (m instanceof org.bukkit.inventory.meta.Damageable d) {
                d.setDamage(3);
            }
        });
        ItemStack pick = new ItemStack(Material.DIAMOND_PICKAXE);
        ItemMeta pickMeta = pick.getItemMeta();
        if (pickMeta != null) {
            pickMeta.displayName(Component.text("TestPick"));
            pick.setItemMeta(pickMeta);
        }
        boolean itemMetaOk = typedHelmet.getItemMeta() instanceof org.bukkit.inventory.meta.ArmorMeta
            && typedHelmet.getItemMeta() instanceof org.bukkit.inventory.meta.Damageable dm
            && dm.getDamage() == 3
            && pick.hasItemMeta()
            && pick.getItemMeta() instanceof org.bukkit.inventory.meta.Damageable;
        if (!itemMetaOk) {
            throw new IllegalStateException("ItemMeta verification failed in ModernPaperPlugin");
        }

        Registry<Enchantment> enchReg = RegistryAccess.registryAccess().getRegistry(RegistryKey.ENCHANTMENT);
        this.registriesOk = ItemStack.empty().isEmpty()
            && itemMetaOk
            && Enchantment.SHARPNESS != null
            && PotionEffectType.SPEED != null
            && Tag.LOGS.isTagged(Material.OAK_LOG)
            && enchReg != null
            && enchReg.get(NamespacedKey.minecraft("sharpness")) != null;

        Bukkit.getGlobalRegionScheduler().run(this, task -> globalTaskRan.set(true));
        Bukkit.getAsyncScheduler().runNow(this, task -> asyncTaskRan.set(true));

        getLifecycleManager().registerEventHandler(LifecycleEvents.COMMANDS, event ->
            event.registrar().register("moderncmd", "Modern Paper demo command", List.of(), new BasicCommand() {
                @Override
                public void execute(CommandSourceStack stack, String[] args) {
                    CommandSender sender = stack.getSender();
                    if (args.length > 0 && "gui".equalsIgnoreCase(args[0]) && sender instanceof Player p) {
                        Inventory gui = Bukkit.createInventory(null, 27, Component.text("ModernShop"));
                        ItemStack sword = new ItemStack(Material.DIAMOND_SWORD, 1);
                        ItemMeta meta = sword.getItemMeta();
                        if (meta != null) {
                            meta.displayName(Component.text("Excalibur"));
                            meta.addEnchant(Enchantment.SHARPNESS, 5, true);
                            sword.setItemMeta(meta);
                        }
                        gui.setItem(13, sword);
                        p.getInventory().addItem(sword);
                        p.openInventory(gui);

                        Scoreboard sb = Bukkit.getScoreboardManager().getMainScoreboard();
                        Team t = sb.getTeam("red");
                        if (t == null) {
                            t = sb.registerNewTeam("red");
                        }
                        t.prefix(Component.text("[RED] "));
                        t.addEntry(p.getName());
                        return;
                    }
                    if (args.length > 0 && "guiswitch".equalsIgnoreCase(args[0]) && sender instanceof Player p) {
                        Inventory guiA = Bukkit.createInventory(null, 9, Component.text("GuiA"));
                        Inventory guiB = Bukkit.createInventory(null, 9, Component.text("GuiB"));
                        closedGuiATitle = "";
                        closedGuiAReason = "";
                        p.openInventory(guiA);
                        p.openInventory(guiB);
                        boolean topIsB = p.getOpenInventory().getTopInventory() == guiB;
                        p.sendMessage("GUI_SWITCH topIsB=" + topIsB
                            + " closedTitle=" + closedGuiATitle
                            + " reason=" + closedGuiAReason);
                        return;
                    }
                    if (args.length > 0 && "voice".equalsIgnoreCase(args[0]) && sender instanceof Player p) {
                        p.sendMessage("VOICE_META port=" + Bukkit.getPort()
                            + " addr=" + (p.getAddress() != null)
                            + " locale=" + p.getLocale()
                            + " brand=" + p.getClientBrandName()
                            + " chans=" + p.getListeningPluginChannels().contains("voicechat:secret"));
                        return;
                    }
                    String msg = "MODERN_OK console=" + (sender instanceof ConsoleCommandSender)
                        + " onlineCount=" + Bukkit.getOnlinePlayers().size()
                        + " probe=" + classProbeOk
                        + " reg=" + registriesOk
                        + " foliaGlobal=" + globalTaskRan.get()
                        + " foliaAsync=" + asyncTaskRan.get()
                        + " perm=" + permOk
                        + " win0=" + win0Ok
                        + " dep=" + depLoadedOk
                        + " alias=" + aliasOk;
                    sender.sendMessage(msg);
                    if (sender instanceof ConsoleCommandSender) {
                        Bukkit.broadcastMessage(msg);
                    }
                }
            })
        );
    }

    @EventHandler
    public void onPlayerLogin(PlayerLoginEvent event) {
        Player player = event.getPlayer();
        this.loginPlayer = player;
        try {
            Class<?> che = Class.forName("org.bukkit.craftbukkit.entity.CraftHumanEntity");
            Field permField = che.getDeclaredField("perm");
            permField.setAccessible(true);
            Object current = permField.get(player);
            if (current instanceof PermissibleBase orig) {
                PermissibleBase custom = new PermissibleBase(player) {
                    @Override
                    public boolean hasPermission(String inName) {
                        if ("modern.lp.injected".equals(inName)) {
                            return true;
                        }
                        return super.hasPermission(inName) || orig.hasPermission(inName);
                    }
                };
                permField.set(player, custom);
                this.loginPerm = custom;
            }
        } catch (Throwable t) {
            getSLF4JLogger().error("PlayerLoginEvent PermissibleInjector failed", t);
        }
    }

    @EventHandler
    public void onJoin(PlayerJoinEvent event) {
        Player player = event.getPlayer();
        try {
            Class<?> che = Class.forName("org.bukkit.craftbukkit.entity.CraftHumanEntity");
            Field permField = che.getDeclaredField("perm");
            permField.setAccessible(true);
            Object current = permField.get(player);
            boolean preserved = (loginPlayer == player) && (current == loginPerm);
            boolean nullPermFalse = !player.hasPermission((String) null);
            boolean customWorked = player.hasPermission("modern.lp.injected");
            this.permOk = preserved && nullPermFalse && customWorked;

            InventoryView win0 = player.getOpenInventory();
            this.win0Ok = win0.getType() == InventoryType.CRAFTING
                && win0.convertSlot(5) == 39
                && win0.getSlotType(5) == InventoryType.SlotType.ARMOR
                && win0.convertSlot(9) == 9
                && win0.convertSlot(36) == 0
                && win0.getSlotType(36) == InventoryType.SlotType.QUICKBAR
                && win0.convertSlot(45) == 40;
        } catch (Throwable t) {
            getSLF4JLogger().error("PermissibleInjector reflection check failed", t);
        }
    }

    @EventHandler
    public void onInventoryClose(InventoryCloseEvent event) {
        String title = PlainTextComponentSerializer.plainText().serialize(event.getView().title());
        if ("GuiA".equals(title)) {
            this.closedGuiATitle = title;
            this.closedGuiAReason = event.getReason().name();
        }
    }

    @EventHandler
    public void onInventoryClick(InventoryClickEvent event) {
        String title = PlainTextComponentSerializer.plainText().serialize(event.getView().title());
        if (title.contains("ModernShop")) {
            event.setCancelled(true);
            event.getWhoClicked().sendMessage("GUI_CLICK_CANCELLED slot=" + event.getRawSlot());
        }
    }
}
