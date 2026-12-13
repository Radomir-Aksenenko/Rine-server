package rine.paper.remap;

import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.HashMap;
import java.util.Map;
import java.util.Set;

/**
 * Mappings from versioned CraftBukkit (`org.bukkit.craftbukkit.v1_XX_RX`),
 * legacy Spigot NMS (`net.minecraft.server.v1_XX_RX.*` and unversioned Spigot 1.17-1.21.x),
 * and legacy Bukkit class/enum names to Paper 26.3 Mojang-mapped internal names.
 */
public final class LegacyMappings {
    private static final String CB_PREFIX = "org/bukkit/craftbukkit/";
    private static final String NMS_PREFIX = "net/minecraft/server/";

    private static final Map<String, String> SPIGOT_SIMPLE_TO_MOJANG = new HashMap<>();
    private static final Map<String, String> INTERNAL_RENAMES = new HashMap<>();
    private static final Set<String> CLASS_TO_INTERFACE = Set.of(
        "org/bukkit/inventory/InventoryView",
        "org/bukkit/entity/Villager$Type",
        "org/bukkit/entity/Villager$Profession",
        "org/bukkit/entity/Frog$Variant",
        "org/bukkit/entity/Cat$Type",
        "org/bukkit/map/MapCursor$Type",
        "org/bukkit/block/banner/PatternType",
        "org/bukkit/Art",
        "org/bukkit/attribute/Attribute",
        "org/bukkit/block/Biome",
        "org/bukkit/Fluid",
        "org/bukkit/Sound"
    );

    static {
        // Core server & networking
        reg("MinecraftServer", "net/minecraft/server/MinecraftServer");
        reg("DedicatedServer", "net/minecraft/server/dedicated/DedicatedServer");
        reg("WorldServer", "net/minecraft/server/level/ServerLevel");
        reg("ServerLevel", "net/minecraft/server/level/ServerLevel");
        reg("EntityPlayer", "net/minecraft/server/level/ServerPlayer");
        reg("ServerPlayer", "net/minecraft/server/level/ServerPlayer");
        reg("PlayerChunkMap", "net/minecraft/server/level/ChunkMap");
        reg("ChunkMap", "net/minecraft/server/level/ChunkMap");
        reg("PlayerChunk", "net/minecraft/server/level/ChunkHolder");
        reg("ChunkHolder", "net/minecraft/server/level/ChunkHolder");
        reg("ChunkProviderServer", "net/minecraft/server/level/ServerChunkCache");
        reg("ServerChunkCache", "net/minecraft/server/level/ServerChunkCache");
        reg("LightEngineThreaded", "net/minecraft/server/level/ThreadedLevelLightEngine");
        reg("ThreadedLevelLightEngine", "net/minecraft/server/level/ThreadedLevelLightEngine");
        reg("PlayerConnection", "net/minecraft/server/network/ServerGamePacketListenerImpl");
        reg("ServerGamePacketListenerImpl", "net/minecraft/server/network/ServerGamePacketListenerImpl");
        reg("ServerCommonPacketListenerImpl", "net/minecraft/server/network/ServerCommonPacketListenerImpl");
        reg("ServerConnection", "net/minecraft/server/network/ServerConnectionListener");
        reg("ServerConnectionListener", "net/minecraft/server/network/ServerConnectionListener");
        reg("PlayerList", "net/minecraft/server/players/PlayerList");
        reg("NetworkManager", "net/minecraft/network/Connection");
        reg("Connection", "net/minecraft/network/Connection");
        reg("PacketDataSerializer", "net/minecraft/network/FriendlyByteBuf");
        reg("FriendlyByteBuf", "net/minecraft/network/FriendlyByteBuf");
        reg("RegistryFriendlyByteBuf", "net/minecraft/network/RegistryFriendlyByteBuf");
        reg("Packet", "net/minecraft/network/protocol/Packet");
        reg("PacketPlayOutChat", "net/minecraft/network/protocol/game/ClientboundSystemChatPacket");
        reg("PacketPlayOutEntityDestroy", "net/minecraft/network/protocol/game/ClientboundRemoveEntitiesPacket");
        reg("PacketPlayOutEntityTeleport", "net/minecraft/network/protocol/game/ClientboundTeleportEntityPacket");
        reg("PacketPlayOutEntityHeadRotation", "net/minecraft/network/protocol/game/ClientboundRotateHeadPacket");
        reg("PacketPlayOutEntityMetadata", "net/minecraft/network/protocol/game/ClientboundSetEntityDataPacket");
        reg("PacketPlayOutEntityEquipment", "net/minecraft/network/protocol/game/ClientboundSetEquipmentPacket");
        reg("PacketPlayOutMount", "net/minecraft/network/protocol/game/ClientboundSetPassengersPacket");
        reg("PacketPlayOutAnimation", "net/minecraft/network/protocol/game/ClientboundSwingAnimationPacket");
        reg("PacketPlayOutSpawnEntity", "net/minecraft/network/protocol/game/ClientboundAddEntityPacket");
        reg("PacketPlayOutSpawnEntityLiving", "net/minecraft/network/protocol/game/ClientboundAddEntityPacket");
        reg("PacketPlayOutPlayerInfo", "net/minecraft/network/protocol/game/ClientboundPlayerInfoUpdatePacket");
        reg("PacketPlayInFlying", "net/minecraft/network/protocol/game/ServerboundMovePlayerPacket");

        // Chat & core
        reg("IChatBaseComponent", "net/minecraft/network/chat/Component");
        reg("ChatComponentText", "net/minecraft/network/chat/Component");
        reg("IChatMutableComponent", "net/minecraft/network/chat/MutableComponent");
        reg("BlockPosition", "net/minecraft/core/BlockPos");
        reg("EnumDirection", "net/minecraft/core/Direction");
        reg("SectionPosition", "net/minecraft/core/SectionPos");
        reg("MinecraftKey", "net/minecraft/resources/ResourceLocation");
        reg("ResourceLocation", "net/minecraft/resources/ResourceLocation");
        reg("IRegistry", "net/minecraft/core/Registry");
        reg("Holder", "net/minecraft/core/Holder");
        reg("NonNullList", "net/minecraft/core/NonNullList");

        // NBT
        reg("NBTBase", "net/minecraft/nbt/Tag");
        reg("NBTTagCompound", "net/minecraft/nbt/CompoundTag");
        reg("NBTTagList", "net/minecraft/nbt/ListTag");
        reg("NBTTagString", "net/minecraft/nbt/StringTag");
        reg("NBTTagInt", "net/minecraft/nbt/IntTag");
        reg("NBTTagByte", "net/minecraft/nbt/ByteTag");
        reg("NBTTagShort", "net/minecraft/nbt/ShortTag");
        reg("NBTTagLong", "net/minecraft/nbt/LongTag");
        reg("NBTTagFloat", "net/minecraft/nbt/FloatTag");
        reg("NBTTagDouble", "net/minecraft/nbt/DoubleTag");
        reg("NBTTagByteArray", "net/minecraft/nbt/ByteArrayTag");
        reg("NBTTagIntArray", "net/minecraft/nbt/IntArrayTag");
        reg("NBTTagLongArray", "net/minecraft/nbt/LongArrayTag");

        // World, chunks, light, biomes
        reg("World", "net/minecraft/world/level/Level");
        reg("Chunk", "net/minecraft/world/level/chunk/LevelChunk");
        reg("IChunkAccess", "net/minecraft/world/level/chunk/ChunkAccess");
        reg("ProtoChunk", "net/minecraft/world/level/chunk/ProtoChunk");
        reg("ChunkSection", "net/minecraft/world/level/chunk/LevelChunkSection");
        reg("NibbleArray", "net/minecraft/world/level/chunk/DataLayer");
        reg("DataLayer", "net/minecraft/world/level/chunk/DataLayer");
        reg("DataPaletteBlock", "net/minecraft/world/level/chunk/PalettedContainer");
        reg("LightEngine", "net/minecraft/world/level/lighting/LevelLightEngine");
        reg("EnumSkyBlock", "net/minecraft/world/level/LightLayer");
        reg("HeightMap", "net/minecraft/world/level/levelgen/Heightmap");
        reg("ChunkGenerator", "net/minecraft/world/level/chunk/ChunkGenerator");
        reg("WorldChunkManager", "net/minecraft/world/level/biome/BiomeSource");
        reg("BiomeBase", "net/minecraft/world/level/biome/Biome");
        reg("IBlockData", "net/minecraft/world/level/block/state/BlockState");
        reg("Block", "net/minecraft/world/level/block/Block");
        reg("Blocks", "net/minecraft/world/level/block/Blocks");
        reg("ChunkCoordIntPair", "net/minecraft/world/level/ChunkPos");
        reg("EnumGamemode", "net/minecraft/world/level/GameType");

        // Items & inventory
        reg("ItemStack", "net/minecraft/world/item/ItemStack");
        reg("Item", "net/minecraft/world/item/Item");
        reg("EnumHand", "net/minecraft/world/InteractionHand");
        reg("EnumItemSlot", "net/minecraft/world/entity/EquipmentSlot");
        reg("Container", "net/minecraft/world/inventory/AbstractContainerMenu");

        // Entities & AI
        reg("Entity", "net/minecraft/world/entity/Entity");
        reg("EntityTypes", "net/minecraft/world/entity/EntityType");
        reg("EntityLiving", "net/minecraft/world/entity/LivingEntity");
        reg("EntityInsentient", "net/minecraft/world/entity/Mob");
        reg("EntityCreature", "net/minecraft/world/entity/PathfinderMob");
        reg("EntityAgeable", "net/minecraft/world/entity/AgeableMob");
        reg("EntityTameableAnimal", "net/minecraft/world/entity/TamableAnimal");
        reg("EntityMonster", "net/minecraft/world/entity/monster/Monster");
        reg("EntityAnimal", "net/minecraft/world/entity/animal/Animal");
        reg("EntityArmorStand", "net/minecraft/world/entity/decoration/ArmorStand");
        reg("EntityHuman", "net/minecraft/world/entity/player/Player");
        reg("EntityZombie", "net/minecraft/world/entity/monster/Zombie");
        reg("EntitySkeleton", "net/minecraft/world/entity/monster/Skeleton");
        reg("EntityCreeper", "net/minecraft/world/entity/monster/Creeper");
        reg("EntityEnderman", "net/minecraft/world/entity/monster/EnderMan");
        reg("EntitySpider", "net/minecraft/world/entity/monster/Spider");
        reg("EntityVillager", "net/minecraft/world/entity/npc/Villager");
        reg("EntityIronGolem", "net/minecraft/world/entity/animal/IronGolem");
        reg("EntityWither", "net/minecraft/world/entity/boss/wither/WitherBoss");
        reg("EntityEnderDragon", "net/minecraft/world/entity/boss/enderdragon/EnderDragon");
        reg("PathfinderGoal", "net/minecraft/world/entity/ai/goal/Goal");
        reg("PathfinderGoalWrapped", "net/minecraft/world/entity/ai/goal/WrappedGoal");
        reg("PathfinderGoalSelector", "net/minecraft/world/entity/ai/goal/GoalSelector");
        reg("PathfinderGoalFloat", "net/minecraft/world/entity/ai/goal/FloatGoal");
        reg("PathfinderGoalMeleeAttack", "net/minecraft/world/entity/ai/goal/MeleeAttackGoal");
        reg("PathfinderGoalRandomStroll", "net/minecraft/world/entity/ai/goal/RandomStrollGoal");
        reg("PathfinderGoalRandomStrollLand", "net/minecraft/world/entity/ai/goal/WaterAvoidingRandomStrollGoal");
        reg("PathfinderGoalLookAtPlayer", "net/minecraft/world/entity/ai/goal/LookAtPlayerGoal");
        reg("PathfinderGoalRandomLookaround", "net/minecraft/world/entity/ai/goal/RandomLookAroundGoal");
        reg("PathfinderGoalPanic", "net/minecraft/world/entity/ai/goal/PanicGoal");
        reg("PathfinderGoalHurtByTarget", "net/minecraft/world/entity/ai/goal/target/HurtByTargetGoal");
        reg("PathfinderGoalNearestAttackableTarget", "net/minecraft/world/entity/ai/goal/target/NearestAttackableTargetGoal");
        reg("NavigationAbstract", "net/minecraft/world/entity/ai/navigation/PathNavigation");
        reg("ControllerMove", "net/minecraft/world/entity/ai/control/MoveControl");
        reg("ControllerLook", "net/minecraft/world/entity/ai/control/LookControl");
        reg("ControllerJump", "net/minecraft/world/entity/ai/control/JumpControl");
        reg("AxisAlignedBB", "net/minecraft/world/phys/AABB");
        reg("Vec3D", "net/minecraft/world/phys/Vec3");
        reg("DataWatcher", "net/minecraft/network/syncher/SynchedEntityData");
        reg("DataWatcherObject", "net/minecraft/network/syncher/EntityDataAccessor");

        // Unversioned Spigot 1.17-1.21.x internal names
        INTERNAL_RENAMES.put("net/minecraft/server/level/WorldServer", "net/minecraft/server/level/ServerLevel");
        INTERNAL_RENAMES.put("net/minecraft/server/level/EntityPlayer", "net/minecraft/server/level/ServerPlayer");
        INTERNAL_RENAMES.put("net/minecraft/server/level/PlayerChunkMap", "net/minecraft/server/level/ChunkMap");
        INTERNAL_RENAMES.put("net/minecraft/server/level/PlayerChunk", "net/minecraft/server/level/ChunkHolder");
        INTERNAL_RENAMES.put("net/minecraft/server/level/ChunkProviderServer", "net/minecraft/server/level/ServerChunkCache");
        INTERNAL_RENAMES.put("net/minecraft/server/level/LightEngineThreaded", "net/minecraft/server/level/ThreadedLevelLightEngine");
        INTERNAL_RENAMES.put("net/minecraft/server/network/PlayerConnection", "net/minecraft/server/network/ServerGamePacketListenerImpl");
        INTERNAL_RENAMES.put("net/minecraft/network/NetworkManager", "net/minecraft/network/Connection");
        INTERNAL_RENAMES.put("net/minecraft/network/PacketDataSerializer", "net/minecraft/network/FriendlyByteBuf");
        INTERNAL_RENAMES.put("net/minecraft/network/chat/IChatBaseComponent", "net/minecraft/network/chat/Component");
        INTERNAL_RENAMES.put("net/minecraft/network/chat/ChatComponentText", "net/minecraft/network/chat/Component");
        INTERNAL_RENAMES.put("net/minecraft/core/BlockPosition", "net/minecraft/core/BlockPos");
        INTERNAL_RENAMES.put("net/minecraft/core/SectionPosition", "net/minecraft/core/SectionPos");
        INTERNAL_RENAMES.put("net/minecraft/core/EnumDirection", "net/minecraft/core/Direction");
        INTERNAL_RENAMES.put("net/minecraft/resources/MinecraftKey", "net/minecraft/resources/ResourceLocation");
        INTERNAL_RENAMES.put("net/minecraft/nbt/NBTBase", "net/minecraft/nbt/Tag");
        INTERNAL_RENAMES.put("net/minecraft/nbt/NBTTagCompound", "net/minecraft/nbt/CompoundTag");
        INTERNAL_RENAMES.put("net/minecraft/nbt/NBTTagList", "net/minecraft/nbt/ListTag");
        INTERNAL_RENAMES.put("net/minecraft/nbt/NBTTagString", "net/minecraft/nbt/StringTag");
        INTERNAL_RENAMES.put("net/minecraft/nbt/NBTTagInt", "net/minecraft/nbt/IntTag");
        INTERNAL_RENAMES.put("net/minecraft/nbt/NBTTagByte", "net/minecraft/nbt/ByteTag");
        INTERNAL_RENAMES.put("net/minecraft/nbt/NBTTagShort", "net/minecraft/nbt/ShortTag");
        INTERNAL_RENAMES.put("net/minecraft/nbt/NBTTagLong", "net/minecraft/nbt/LongTag");
        INTERNAL_RENAMES.put("net/minecraft/nbt/NBTTagFloat", "net/minecraft/nbt/FloatTag");
        INTERNAL_RENAMES.put("net/minecraft/nbt/NBTTagDouble", "net/minecraft/nbt/DoubleTag");
        INTERNAL_RENAMES.put("net/minecraft/world/level/World", "net/minecraft/world/level/Level");
        INTERNAL_RENAMES.put("net/minecraft/world/level/chunk/Chunk", "net/minecraft/world/level/chunk/LevelChunk");
        INTERNAL_RENAMES.put("net/minecraft/world/level/chunk/IChunkAccess", "net/minecraft/world/level/chunk/ChunkAccess");
        INTERNAL_RENAMES.put("net/minecraft/world/level/chunk/ChunkSection", "net/minecraft/world/level/chunk/LevelChunkSection");
        INTERNAL_RENAMES.put("net/minecraft/world/level/chunk/NibbleArray", "net/minecraft/world/level/chunk/DataLayer");
        INTERNAL_RENAMES.put("net/minecraft/world/level/lighting/LightEngine", "net/minecraft/world/level/lighting/LevelLightEngine");
        INTERNAL_RENAMES.put("net/minecraft/world/level/EnumSkyBlock", "net/minecraft/world/level/LightLayer");
        INTERNAL_RENAMES.put("net/minecraft/world/level/levelgen/HeightMap", "net/minecraft/world/level/levelgen/Heightmap");
        INTERNAL_RENAMES.put("net/minecraft/world/level/biome/WorldChunkManager", "net/minecraft/world/level/biome/BiomeSource");
        INTERNAL_RENAMES.put("net/minecraft/world/level/biome/BiomeBase", "net/minecraft/world/level/biome/Biome");
        INTERNAL_RENAMES.put("net/minecraft/world/level/block/state/IBlockData", "net/minecraft/world/level/block/state/BlockState");
        INTERNAL_RENAMES.put("net/minecraft/world/level/ChunkCoordIntPair", "net/minecraft/world/level/ChunkPos");
        INTERNAL_RENAMES.put("net/minecraft/world/entity/EntityLiving", "net/minecraft/world/entity/LivingEntity");
        INTERNAL_RENAMES.put("net/minecraft/world/entity/EntityInsentient", "net/minecraft/world/entity/Mob");
        INTERNAL_RENAMES.put("net/minecraft/world/entity/EntityCreature", "net/minecraft/world/entity/PathfinderMob");
        INTERNAL_RENAMES.put("net/minecraft/world/entity/ai/goal/PathfinderGoal", "net/minecraft/world/entity/ai/goal/Goal");
        INTERNAL_RENAMES.put("net/minecraft/world/entity/ai/goal/PathfinderGoalWrapped", "net/minecraft/world/entity/ai/goal/WrappedGoal");
        INTERNAL_RENAMES.put("net/minecraft/world/entity/ai/goal/PathfinderGoalSelector", "net/minecraft/world/entity/ai/goal/GoalSelector");
        INTERNAL_RENAMES.put("net/minecraft/world/entity/ai/navigation/NavigationAbstract", "net/minecraft/world/entity/ai/navigation/PathNavigation");
        INTERNAL_RENAMES.put("net/minecraft/world/entity/ai/control/ControllerMove", "net/minecraft/world/entity/ai/control/MoveControl");
        INTERNAL_RENAMES.put("net/minecraft/world/entity/ai/control/ControllerLook", "net/minecraft/world/entity/ai/control/LookControl");
        INTERNAL_RENAMES.put("net/minecraft/world/entity/ai/control/ControllerJump", "net/minecraft/world/entity/ai/control/JumpControl");
        INTERNAL_RENAMES.put("net/minecraft/world/phys/AxisAlignedBB", "net/minecraft/world/phys/AABB");
        INTERNAL_RENAMES.put("net/minecraft/world/phys/Vec3D", "net/minecraft/world/phys/Vec3");
        INTERNAL_RENAMES.put("net/minecraft/network/syncher/DataWatcher", "net/minecraft/network/syncher/SynchedEntityData");
        INTERNAL_RENAMES.put("net/minecraft/network/syncher/DataWatcherObject", "net/minecraft/network/syncher/EntityDataAccessor");

        // Paper Commodore Bukkit class renames
        INTERNAL_RENAMES.put("org/spigotmc/event/entity/EntityMountEvent", "org/bukkit/event/entity/EntityMountEvent");
        INTERNAL_RENAMES.put("org/spigotmc/event/entity/EntityDismountEvent", "org/bukkit/event/entity/EntityDismountEvent");
        INTERNAL_RENAMES.put("org/bukkit/entity/TextDisplay$TextAligment", "org/bukkit/entity/TextDisplay$TextAlignment");
        INTERNAL_RENAMES.put("org/bukkit/block/data/type/PinkPetals", "org/bukkit/block/data/type/FlowerBed");
        INTERNAL_RENAMES.put("org/bukkit/block/data/type/PointedDripstone", "org/bukkit/block/data/type/Speleothem");
        INTERNAL_RENAMES.put("org/bukkit/block/data/type/PointedDripstone$Thickness", "org/bukkit/block/data/type/Speleothem$Thickness");
    }

    private LegacyMappings() {}

    private static void reg(String spigotSimple, String mojangInternal) {
        SPIGOT_SIMPLE_TO_MOJANG.put(spigotSimple, mojangInternal);
    }

    public static boolean isClassToInterface(String internalName) {
        return CLASS_TO_INTERFACE.contains(internalName);
    }

    private static boolean isVersionSegment(String seg) {
        if (seg.length() < 5 || seg.charAt(0) != 'v') return false;
        int rIdx = seg.indexOf("_R");
        return rIdx > 1 && Character.isDigit(seg.charAt(1));
    }

    public static String mapInternalName(String internalName) {
        if (internalName == null || internalName.isEmpty()) return internalName;

        if (internalName.startsWith(CB_PREFIX)) {
            int restStart = CB_PREFIX.length();
            int slash = internalName.indexOf('/', restStart);
            String seg = slash < 0 ? internalName.substring(restStart) : internalName.substring(restStart, slash);
            if (isVersionSegment(seg)) {
                return slash < 0 ? "org/bukkit/craftbukkit" : CB_PREFIX + internalName.substring(slash + 1);
            }
            return internalName;
        }

        if (internalName.startsWith(NMS_PREFIX)) {
            int restStart = NMS_PREFIX.length();
            int slash = internalName.indexOf('/', restStart);
            if (slash > restStart) {
                String seg = internalName.substring(restStart, slash);
                if (isVersionSegment(seg)) {
                    String simple = internalName.substring(slash + 1);
                    String mapped = SPIGOT_SIMPLE_TO_MOJANG.get(simple);
                    if (mapped != null) return mapped;
                }
            }
        }

        String direct = INTERNAL_RENAMES.get(internalName);
        return direct != null ? direct : internalName;
    }

    public static String mapDotName(String dotName) {
        if (dotName == null || dotName.isEmpty()) return dotName;
        if (dotName.startsWith("[")) {
            int idx = dotName.indexOf('L');
            if (idx > 0 && dotName.endsWith(";")) {
                String inner = dotName.substring(idx + 1, dotName.length() - 1);
                String mapped = mapInternalName(inner.replace('.', '/')).replace('/', '.');
                return dotName.substring(0, idx + 1) + mapped + ";";
            }
            return dotName;
        }
        if (dotName.indexOf('/') >= 0) {
            return mapInternalName(dotName);
        }
        return mapInternalName(dotName.replace('.', '/')).replace('/', '.');
    }

    public static String mapFieldName(String mappedOwner, String name, String mappedDesc) {
        if ("net/minecraft/server/level/ServerPlayer".equals(mappedOwner)) {
            if ("Lnet/minecraft/server/network/ServerGamePacketListenerImpl;".equals(mappedDesc)
                || "playerConnection".equals(name)) {
                return "connection";
            }
        }
        if ("net/minecraft/server/network/ServerGamePacketListenerImpl".equals(mappedOwner)
            || "net/minecraft/server/network/ServerCommonPacketListenerImpl".equals(mappedOwner)) {
            if ("Lnet/minecraft/network/Connection;".equals(mappedDesc) || "networkManager".equals(name)) {
                return "connection";
            }
        }
        if ("net/minecraft/network/Connection".equals(mappedOwner)) {
            if ("Lio/netty/channel/Channel;".equals(mappedDesc) || "k".equals(name) || "m".equals(name) || "n".equals(name)) {
                return "channel";
            }
        }
        if ("net/minecraft/world/entity/Mob".equals(mappedOwner)) {
            if ("bO".equals(name) || "bN".equals(name) || "bP".equals(name) || "bS".equals(name)) return "goalSelector";
            if ("bQ".equals(name) || "bT".equals(name)) return "targetSelector";
        }
        if ("net/minecraft/world/entity/ai/goal/GoalSelector".equals(mappedOwner)) {
            if ("Ljava/util/Set;".equals(mappedDesc) || "d".equals(name) || "c".equals(name)) return "availableGoals";
        }
        if ("net/minecraft/server/level/ServerChunkCache".equals(mappedOwner)) {
            if ("Lnet/minecraft/server/level/ChunkMap;".equals(mappedDesc) || "playerChunkMap".equals(name)) return "chunkMap";
            if ("Lnet/minecraft/server/level/ThreadedLevelLightEngine;".equals(mappedDesc)) return "lightEngine";
        }
        if ("net/minecraft/server/level/ChunkMap".equals(mappedOwner)) {
            if ("Lnet/minecraft/server/level/ThreadedLevelLightEngine;".equals(mappedDesc)) return "lightEngine";
        }
        return name;
    }

    public static String mapMethodName(String mappedOwner, String name, String mappedDesc) {
        if ("net/minecraft/server/network/ServerGamePacketListenerImpl".equals(mappedOwner)
            || "net/minecraft/server/network/ServerCommonPacketListenerImpl".equals(mappedOwner)) {
            if ("(Lnet/minecraft/network/protocol/Packet;)V".equals(mappedDesc)
                && ("sendPacket".equals(name) || "a".equals(name) || "b".equals(name))) {
                return "send";
            }
        }
        if ("net/minecraft/nbt/CompoundTag".equals(mappedOwner)) {
            return switch (name) {
                case "setString" -> "putString";
                case "setInt" -> "putInt";
                case "setBoolean" -> "putBoolean";
                case "setByte" -> "putByte";
                case "setShort" -> "putShort";
                case "setLong" -> "putLong";
                case "setFloat" -> "putFloat";
                case "setDouble" -> "putDouble";
                case "setByteArray" -> "putByteArray";
                case "setIntArray" -> "putIntArray";
                case "set" -> "put";
                case "hasKey" -> "contains";
                default -> name;
            };
        }
        if ("net/minecraft/world/entity/Entity".equals(mappedOwner)) {
            if ("getUniqueID".equals(name)) return "getUUID";
            if (("setLocation".equals(name) || "setPosition".equals(name)) && "(DDD)V".equals(mappedDesc)) return "setPos";
            if ("getWorld".equals(name) && "()Lnet/minecraft/world/level/Level;".equals(mappedDesc)) return "level";
        }
        if ("net/minecraft/server/level/ServerLevel".equals(mappedOwner)
            || "net/minecraft/world/level/Level".equals(mappedOwner)) {
            if ("getChunkProvider".equals(name)) return "getChunkSource";
            if ("addEntity".equals(name) && "(Lnet/minecraft/world/entity/Entity;)Z".equals(mappedDesc)) return "addFreshEntity";
        }
        if ("net/minecraft/world/entity/ai/goal/GoalSelector".equals(mappedOwner)) {
            if ("a".equals(name) && "(ILnet/minecraft/world/entity/ai/goal/Goal;)V".equals(mappedDesc)) return "addGoal";
            if ("a".equals(name) && "(Lnet/minecraft/world/entity/ai/goal/Goal;)V".equals(mappedDesc)) return "removeGoal";
            if ("b".equals(name) && "()Ljava/util/Set;".equals(mappedDesc)) return "getAvailableGoals";
        }
        return name;
    }

    public static Field resolveReflectedField(Class<?> cls, String name) {
        String mapped = mapFieldName(cls.getName().replace('.', '/'), name, "");
        if (!mapped.equals(name)) {
            try {
                return cls.getDeclaredField(mapped);
            } catch (NoSuchFieldException ignored) {
            }
        }
        if ("playerConnection".equals(name)) {
            return findFieldByTypeName(cls, "net.minecraft.server.network.ServerGamePacketListenerImpl");
        }
        if ("networkManager".equals(name)) {
            return findFieldByTypeName(cls, "net.minecraft.network.Connection");
        }
        if ("playerChunkMap".equals(name)) {
            return findFieldByTypeName(cls, "net.minecraft.server.level.ChunkMap");
        }
        return null;
    }

    public static Method resolveReflectedMethod(Class<?> cls, String name, Class<?>[] params) {
        StringBuilder desc = new StringBuilder("(");
        if (params != null) {
            for (Class<?> p : params) {
                desc.append(p == null ? "Ljava/lang/Object;" : p.descriptorString());
            }
        }
        desc.append(")");
        String owner = cls.getName().replace('.', '/');
        String mapped = mapMethodName(owner, name, desc.toString() + "V");
        if (mapped.equals(name)) {
            mapped = mapMethodName(owner, name, desc.toString() + "Z");
        }
        if (mapped.equals(name)) {
            mapped = mapMethodName(owner, name, desc.toString() + "Ljava/util/Set;");
        }
        if (!mapped.equals(name)) {
            try {
                return cls.getDeclaredMethod(mapped, params);
            } catch (NoSuchMethodException ignored) {
            }
        }
        return null;
    }

    private static Field findFieldByTypeName(Class<?> cls, String typeName) {
        for (Class<?> cur = cls; cur != null; cur = cur.getSuperclass()) {
            for (Field f : cur.getDeclaredFields()) {
                if (f.getType().getName().equals(typeName)) {
                    return f;
                }
            }
        }
        return null;
    }
}
