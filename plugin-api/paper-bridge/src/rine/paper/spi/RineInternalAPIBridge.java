package rine.paper.spi;

import com.destroystokyo.paper.SkinParts;
import io.papermc.paper.InternalAPIBridge;
import io.papermc.paper.command.brigadier.CommandSourceStack;
import io.papermc.paper.datacomponent.item.ResolvableProfile;
import io.papermc.paper.entity.poi.PoiType;
import io.papermc.paper.persistence.PersistentDataKey;
import io.papermc.paper.plugin.lifecycle.event.LifecycleEventManager;
import io.papermc.paper.world.damagesource.CombatEntry;
import io.papermc.paper.world.damagesource.FallLocationType;
import net.kyori.adventure.key.Key;
import net.kyori.adventure.text.Component;
import net.kyori.adventure.text.flattener.ComponentFlattener;
import org.bukkit.GameRule;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Statistic;
import org.bukkit.attribute.Attributable;
import org.bukkit.block.Biome;
import org.bukkit.command.CommandSender;
import org.bukkit.craftbukkit.inventory.CraftItemStack;
import org.bukkit.damage.DamageEffect;
import org.bukkit.damage.DamageSource;
import org.bukkit.damage.DamageType;
import org.bukkit.enchantments.EnchantmentOffer;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Pose;
import org.bukkit.entity.SpawnCategory;
import org.bukkit.inventory.ItemStack;
import org.bukkit.persistence.PersistentDataType;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.java.JavaPlugin;
import rine.paper.Proxies;
import rine.paper.RineLifecycleEventManager;

import java.util.Collections;
import java.util.IdentityHashMap;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.BooleanSupplier;
import java.util.function.Function;
import java.util.function.Predicate;

/** ServiceLoader SPI for `io.papermc.paper.InternalAPIBridge` required by `JavaPlugin.<init>()`. */
@SuppressWarnings({"deprecation", "removal", "unchecked"})
public final class RineInternalAPIBridge implements InternalAPIBridge {
    private static final Map<JavaPlugin, RineLifecycleEventManager<Plugin>> PLUGIN_LIFECYCLE_MANAGERS =
        Collections.synchronizedMap(new IdentityHashMap<>());

    public static RineLifecycleEventManager<Plugin> getLifecycleManager(JavaPlugin plugin) {
        return plugin == null ? null : PLUGIN_LIFECYCLE_MANAGERS.get(plugin);
    }

    public static void removeLifecycleManager(JavaPlugin plugin) {
        if (plugin != null) PLUGIN_LIFECYCLE_MANAGERS.remove(plugin);
    }
    @Override public Biome constructLegacyCustomBiome() { return null; }
    @Override public CombatEntry createCombatEntry(LivingEntity entity, DamageSource damageSource, float damage) { return null; }
    @Override public CombatEntry createCombatEntry(DamageSource damageSource, float damage, FallLocationType fallLocationType, float fallDistance) { return null; }
    @Override public Predicate<CommandSourceStack> restricted(Predicate<CommandSourceStack> predicate, boolean restricted) { return predicate; }
    @Override public ResolvableProfile defaultMannequinProfile() { return null; }
    @Override public SkinParts.Mutable allSkinParts() { return null; }
    @Override public Component defaultMannequinDescription() { return Component.empty(); }
    @Override public <MODERN, LEGACY> GameRule<LEGACY> legacyGameRuleBridge(GameRule<MODERN> rule, Function<LEGACY, MODERN> f1, Function<MODERN, LEGACY> f2, Class<LEGACY> c) { return null; }
    @Override public Set<Pose> validMannequinPoses() { return Collections.emptySet(); }
    @Override public PoiType.Occupancy createOccupancy(String enumNameEntry) { return null; }
    @Override public DamageSource.Builder createDamageSourceBuilder(DamageType damageType) {
        final DamageSource.Builder[] self = new DamageSource.Builder[1];
        self[0] = Proxies.implement(DamageSource.Builder.class, new Object() {
            private Entity causing;
            private Entity direct;
            private org.bukkit.Location loc;
            public DamageSource.Builder withCausingEntity(Entity entity) { this.causing = entity; return self[0]; }
            public DamageSource.Builder withDirectEntity(Entity entity) { this.direct = entity; return self[0]; }
            public DamageSource.Builder withDamageLocation(org.bukkit.Location location) { this.loc = location; return self[0]; }
            public DamageSource build() {
                final Entity c = causing;
                final Entity d = direct;
                final org.bukkit.Location l = loc;
                return Proxies.implement(DamageSource.class, new Object() {
                    public DamageType getDamageType() { return damageType; }
                    public Entity getCausingEntity() { return c; }
                    public Entity getDirectEntity() { return d; }
                    public org.bukkit.Location getDamageLocation() { return l; }
                    public org.bukkit.Location getSourceLocation() { return l; }
                    public boolean isIndirect() { return c != null && d != null && c != d; }
                    public float getFoodExhaustion() { return 0.1f; }
                    public boolean scalesWithDifficulty() { return false; }
                });
            }
        });
        return self[0];
    }
    @Override public DamageEffect getDamageEffect(String key) { return null; }
    @Override public String getTranslationKey(EntityType entityType) { return "entity.minecraft." + entityType.name().toLowerCase(); }
    @Override public SpawnCategory getSpawnCategory(EntityType entityType) { return SpawnCategory.MISC; }
    @Override public ItemStack deserializeItem(byte[] data) {
        if (data == null || data.length < 5) return CraftItemStack.emptyStack();
        try (java.io.DataInputStream dis = new java.io.DataInputStream(new java.io.ByteArrayInputStream(data))) {
            if (dis.readByte() == 'R' && dis.readByte() == 'I' && dis.readByte() == 1) {
                String matName = dis.readUTF();
                int amt = dis.readInt();
                boolean hasSnbt = dis.readBoolean();
                String snbt = hasSnbt ? dis.readUTF() : null;
                Material mat = Material.matchMaterial(matName);
                if (mat == null || mat.isAir() || !mat.isItem() || amt <= 0) return CraftItemStack.emptyStack();
                ItemStack stack = CraftItemStack.asCraftMirror(
                    new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Item.byId("minecraft:" + mat.name().toLowerCase()), amt)
                );
                if (snbt != null && !snbt.isEmpty()) {
                    stack.setItemMeta(rine.paper.RineServer.SimpleItemMeta.fromComponentsSnbt(mat, snbt).asBukkit());
                }
                return stack;
            }
        } catch (Throwable ignored) {}
        return CraftItemStack.emptyStack();
    }
    @Override public boolean hasDefaultEntityAttributes(NamespacedKey entityKey) { return false; }
    @Override public Attributable getDefaultEntityAttributes(NamespacedKey entityKey) { return null; }
    @Override public String getStatisticCriteriaKey(Statistic statistic) { return statistic.name().toLowerCase(); }
    @Override public LifecycleEventManager<Plugin> createPluginLifecycleEventManager(JavaPlugin plugin, BooleanSupplier check) {
        String name = (plugin != null && plugin.getPluginMeta() != null) ? plugin.getPluginMeta().getName() : "paper";
        RineLifecycleEventManager<Plugin> mgr = new RineLifecycleEventManager<>(plugin, name);
        if (plugin != null) PLUGIN_LIFECYCLE_MANAGERS.put(plugin, mgr);
        return mgr;
    }
    @Override public ItemStack createEmptyStack() { return CraftItemStack.emptyStack(); }
    @Override public Component resolveWithContext(Component component, CommandSender context, Entity scoreboardSubject, boolean bypass) { return component; }
    @Override public ComponentFlattener componentFlattener() { return ComponentFlattener.basic(); }
    @Override public <C> PersistentDataKey<C> createPersistentDataKey(Key key, PersistentDataType<?, C> type) { return null; }
    @Override public EnchantmentOffer[] rollEnchantmentOffers(ItemStack targetStack, int seed, int bookshelfCount, int offerAmount) { return new EnchantmentOffer[0]; }
}
