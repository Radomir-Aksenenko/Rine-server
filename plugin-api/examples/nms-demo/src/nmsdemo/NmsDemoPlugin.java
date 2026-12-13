package nmsdemo;

import com.mojang.authlib.GameProfile;
import io.netty.channel.Channel;
import io.netty.channel.ChannelDuplexHandler;
import io.netty.channel.ChannelHandlerContext;
import io.netty.channel.ChannelPromise;
import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.network.protocol.RawPacket;
import net.minecraft.network.protocol.game.ClientboundAddEntityPacket;
import net.minecraft.network.protocol.game.ClientboundPlayerInfoUpdatePacket;
import net.minecraft.network.protocol.game.ClientboundRotateHeadPacket;
import net.minecraft.network.protocol.game.CorePlayPackets;
import net.minecraft.network.protocol.game.ServerboundMovePlayerPacket;
import rine.paper.nms.PacketEventsAdapter;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ChunkMap;
import net.minecraft.server.level.ServerChunkCache;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.level.ThreadedLevelLightEngine;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.ai.goal.Goal;
import net.minecraft.world.entity.ai.goal.GoalSelector;
import net.minecraft.world.entity.ai.goal.LookAtPlayerGoal;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.BiomeSource;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.DataLayer;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.LevelChunkSection;
import net.minecraft.world.level.levelgen.Heightmap;
import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.command.Command;
import org.bukkit.command.CommandSender;
import org.bukkit.craftbukkit.CraftServer;
import org.bukkit.craftbukkit.CraftWorld;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.craftbukkit.entity.CraftZombie;
import org.bukkit.craftbukkit.inventory.CraftItemStack;
import org.bukkit.craftbukkit.util.CraftMagicNumbers;
import org.bukkit.entity.Player;
import org.bukkit.entity.Zombie;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.plugin.java.JavaPlugin;

import java.lang.reflect.Field;
import java.util.List;
import java.util.Set;
import java.util.UUID;

/**
 * Integration plugin exercising all 4 real-world NMS/CraftBukkit/Netty patterns:
 * 1. ProtocolLib / GrimAC: CraftServer package check + CraftPlayer.getHandle().connection.connection.channel.pipeline().addBefore("packet_handler", ...)
 * 2. FAWE: CraftWorld.getHandle() -> ServerLevel -> LevelChunk -> LevelChunkSection -> bulk binary JNI flush
 * 3. Citizens: MinecraftServer + synthetic NPC ServerPlayer + GameProfile + ClientboundPlayerInfoUpdatePacket / AddEntity / RotateHead
 * 4. CraftItemStack / CompoundTag / CraftMagicNumbers
 */
public final class NmsDemoPlugin extends JavaPlugin implements Listener {
    @Override
    public void onEnable() {
        Bukkit.getPluginManager().registerEvents(this, this);
    }

    @EventHandler
    public void onJoin(PlayerJoinEvent event) {
        Player p = event.getPlayer();
        // ProtocolLib / GrimAC pattern: inject Netty ChannelDuplexHandler before "packet_handler"
        ServerPlayer sp = ((CraftPlayer) p).getHandle();
        Channel ch = sp.connection.connection.channel;
        ch.pipeline().addBefore("packet_handler", "rine_nms_demo_interceptor", new ChannelDuplexHandler() {
            @Override
            public void channelRead(ChannelHandlerContext ctx, Object msg) throws Exception {
                // GrimAC pattern: cancel suspicious high-Y move packet (y > 9000), rewrite y==500 -> y==64
                if (msg instanceof ServerboundMovePlayerPacket move && move.hasPosition()) {
                    if (move.getY(0) > 9000.0) {
                        return; // CANCELLED!
                    }
                    if (move.getY(0) == 500.0) {
                        move.setPos(move.getX(0), 64.0, move.getZ(0));
                    }
                }
                super.channelRead(ctx, msg);
            }

            @Override
            public void write(ChannelHandlerContext ctx, Object msg, ChannelPromise promise) throws Exception {
                // ProtocolLib pattern: cancel outbound raw packet id 999
                if (msg instanceof RawPacket rp && rp.packetId() == 999) {
                    promise.trySuccess();
                    return;
                }
                super.write(ctx, msg, promise);
            }
        });
        // Milestone 5C: PacketEventsAdapter typed play packet interception
        PacketEventsAdapter.attach(p, "rine_packetevents_demo", new PacketEventsAdapter.PacketListener() {
            @Override
            public void onPacketReceive(PacketEventsAdapter.PacketEvent ev) {
                if (ev.getPacket() instanceof CorePlayPackets.ServerboundSetCarriedItemPacket carried) {
                    if (carried.getSlot() == 7) {
                        ev.setCancelled(true);
                    } else if (carried.getSlot() == 4) {
                        carried.setSlot((short) 2);
                    }
                }
            }

            @Override
            public void onPacketSend(PacketEventsAdapter.PacketEvent ev) {
                if (ev.getPacket() instanceof CorePlayPackets.ClientboundSetHealthPacket hp && hp.getHealth() == 1.0f) {
                    hp.setHealth(20.0f);
                }
            }
        });
    }

    @Override
    public boolean onCommand(CommandSender sender, Command command, String label, String[] args) {
        if (!(sender instanceof Player p)) return true;

        // 1. CraftServer package & MinecraftServer check
        String cbPkg = Bukkit.getServer().getClass().getPackage().getName();
        MinecraftServer mcServer = ((CraftServer) Bukkit.getServer()).getServer();

        // 2. FAWE / Iris / Terra pattern: direct LevelChunkSection + biomes + light + heightmap + BiomeSource
        ServerLevel level = ((CraftWorld) p.getWorld()).getHandle();
        LevelChunk chunk = level.getChunk(0, 0);
        LevelChunkSection sec = chunk.getSection(chunk.getSectionIndex(64));
        BlockState diamond = Blocks.DIAMOND_BLOCK.defaultBlockState();
        sec.setBlockState(1, 0, 2, diamond, false);
        sec.setNoiseBiome(0, 0, 0, Biome.of("minecraft:desert"));
        sec.flush(false);

        ServerChunkCache chunkSource = level.getChunkSource();
        int hmY = chunk.getHeight(Heightmap.Types.MOTION_BLOCKING, 0, 0);
        BiomeSource biomeSource = chunkSource.getGenerator().getBiomeSource();
        String sampledBiome = biomeSource.getNoiseBiome(0, 16, 0, net.minecraft.world.level.biome.Climate.empty()).value().getKey();
        ThreadedLevelLightEngine light = chunkSource.getLightEngine();
        DataLayer dl = new DataLayer(15);
        light.queueSectionData(LightLayer.BLOCK, SectionPos.of(0, 4, 0), dl);
        light.relight(List.of(new ChunkPos(0, 0)), null, null);
        try {
            Field cmField = ServerChunkCache.class.getDeclaredField("chunkMap");
            ChunkMap cm = (ChunkMap) cmField.get(chunkSource);
            cm.getLightEngine();
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }

        // 2b. Mob GoalSelector reflection + custom Java Goal + navigation
        Zombie bukkitZombie = p.getWorld().spawn(p.getLocation(), Zombie.class);
        net.minecraft.world.entity.monster.Zombie nmsZombie = ((CraftZombie) bukkitZombie).getHandle();
        try {
            Field gsField = Mob.class.getDeclaredField("goalSelector");
            gsField.setAccessible(true);
            GoalSelector gs = (GoalSelector) gsField.get(nmsZombie);
            Field availField = GoalSelector.class.getDeclaredField("availableGoals");
            availField.setAccessible(true);
            @SuppressWarnings("unchecked")
            Set<Object> avail = (Set<Object>) availField.get(gs);
            avail.clear();
            gs.addGoal(1, new LookAtPlayerGoal(nmsZombie, net.minecraft.world.entity.player.Player.class, 8.0f));
            gs.addGoal(2, new Goal() {
                @Override public boolean canUse() { return true; }
                @Override public void start() {
                    nmsZombie.getNavigation().moveTo(12.0, 64.0, 12.0, 1.25);
                }
            });
            nmsZombie.setNoAi(false);
            nmsZombie.setPersistenceRequired(true);
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }

        // 3. Citizens pattern: synthetic NPC ServerPlayer + packets sent via ServerPlayer.connection.send(...)
        ServerPlayer viewer = ((CraftPlayer) p).getHandle();
        ServerPlayer npc = new ServerPlayer(mcServer, level, new GameProfile(UUID.randomUUID(), "RineGuard"));
        npc.setPos(10.0, 64.0, 10.0);
        viewer.connection.send(new ClientboundPlayerInfoUpdatePacket(ClientboundPlayerInfoUpdatePacket.Action.ADD_PLAYER, npc));
        viewer.connection.send(new ClientboundAddEntityPacket(npc.getId(), npc.getUUID(), 128, 10.0, 64.0, 10.0, 0f, 0f, 0f, 0));
        viewer.connection.send(new ClientboundRotateHeadPacket(npc, (byte) 64));

        // 4. CraftItemStack + CompoundTag + CraftMagicNumbers
        var nmsStack = CraftItemStack.asNMSCopy(new ItemStack(Material.DIAMOND_SWORD, 1));
        CompoundTag tag = nmsStack.getOrCreateTag();
        tag.putString("rine_tag", "ok");
        int dataVer = CraftMagicNumbers.INSTANCE.getDataVersion();

        p.sendMessage("NMS_OK pkg=" + cbPkg + " ver=" + dataVer + " tag=" + tag.getString("rine_tag")
            + " hm=" + hmY + " biome=" + sampledBiome);
        return true;
    }
}
