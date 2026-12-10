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

import java.util.Collections;
import java.util.Set;
import java.util.function.BooleanSupplier;
import java.util.function.Function;
import java.util.function.Predicate;

/** ServiceLoader SPI for `io.papermc.paper.InternalAPIBridge` required by `JavaPlugin.<init>()`. */
@SuppressWarnings({"deprecation", "removal", "unchecked"})
public final class RineInternalAPIBridge implements InternalAPIBridge {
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
    @Override public ItemStack deserializeItem(byte[] data) { return new ItemStack(Material.AIR); }
    @Override public boolean hasDefaultEntityAttributes(NamespacedKey entityKey) { return false; }
    @Override public Attributable getDefaultEntityAttributes(NamespacedKey entityKey) { return null; }
    @Override public String getStatisticCriteriaKey(Statistic statistic) { return statistic.name().toLowerCase(); }
    @Override public LifecycleEventManager<Plugin> createPluginLifecycleEventManager(JavaPlugin plugin, BooleanSupplier check) {
        return Proxies.implement(LifecycleEventManager.class, null);
    }
    @Override public ItemStack createEmptyStack() { return new ItemStack(Material.AIR, 0); }
    @Override public Component resolveWithContext(Component component, CommandSender context, Entity scoreboardSubject, boolean bypass) { return component; }
    @Override public ComponentFlattener componentFlattener() { return ComponentFlattener.basic(); }
    @Override public <C> PersistentDataKey<C> createPersistentDataKey(Key key, PersistentDataType<?, C> type) { return null; }
    @Override public EnchantmentOffer[] rollEnchantmentOffers(ItemStack targetStack, int seed, int bookshelfCount, int offerAmount) { return new EnchantmentOffer[0]; }
}
