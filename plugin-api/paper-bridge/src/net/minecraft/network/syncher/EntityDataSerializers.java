package net.minecraft.network.syncher;

import com.mojang.authlib.GameProfile;
import com.mojang.authlib.properties.Property;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.GlobalPos;
import net.minecraft.core.Rotations;
import net.minecraft.core.particles.ColorParticleOption;
import net.minecraft.core.particles.ParticleOptions;
import net.minecraft.core.particles.ParticleTypes;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.chat.Component;
import net.minecraft.network.codec.StreamCodec;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.world.entity.HumanoidArm;
import net.minecraft.world.entity.Pose;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;

import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.OptionalInt;
import java.util.UUID;

/**
 * Vanilla 26.3 (Protocol 777) `net.minecraft.network.syncher.EntityDataSerializers`.
 * Registration order `0..43` matches `Paper-26.3` `EntityDataSerializers.java` identically.
 */
public final class EntityDataSerializers {
    private static final List<EntityDataSerializer<?>> SERIALIZERS = new ArrayList<>();

    public static final EntityDataSerializer<Byte> BYTE = EntityDataSerializer.forValueType(
        StreamCodec.<FriendlyByteBuf, Byte>of((buf, v) -> buf.writeByte(v), FriendlyByteBuf::readByte)
    );
    public static final EntityDataSerializer<Integer> INT = EntityDataSerializer.forValueType(
        StreamCodec.of(FriendlyByteBuf::writeVarInt, FriendlyByteBuf::readVarInt)
    );
    public static final EntityDataSerializer<Long> LONG = EntityDataSerializer.forValueType(
        StreamCodec.of(FriendlyByteBuf::writeVarLong, FriendlyByteBuf::readVarLong)
    );
    public static final EntityDataSerializer<Float> FLOAT = EntityDataSerializer.forValueType(
        StreamCodec.of(FriendlyByteBuf::writeFloat, FriendlyByteBuf::readFloat)
    );
    public static final EntityDataSerializer<String> STRING = EntityDataSerializer.forValueType(
        StreamCodec.of(FriendlyByteBuf::writeUtf, FriendlyByteBuf::readUtf)
    );
    public static final EntityDataSerializer<Component> COMPONENT = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, comp) -> buf.writeNetworkNbt(comp == null ? Component.empty().toNbt() : comp.toNbt()),
            buf -> Component.fromNbt(buf.readNetworkNbt())
        )
    );
    public static final EntityDataSerializer<Optional<Component>> OPTIONAL_COMPONENT = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, opt) -> {
                if (opt != null && opt.isPresent()) {
                    buf.writeBoolean(true);
                    buf.writeNetworkNbt(opt.get().toNbt());
                } else {
                    buf.writeBoolean(false);
                }
            },
            buf -> buf.readBoolean() ? Optional.of(Component.fromNbt(buf.readNetworkNbt())) : Optional.empty()
        )
    );
    public static final EntityDataSerializer<ItemStack> ITEM_STACK = new EntityDataSerializer<>() {
        @Override
        public StreamCodec<? super RegistryFriendlyByteBuf, ItemStack> codec() {
            return ItemStack.OPTIONAL_STREAM_CODEC;
        }

        @Override
        public ItemStack copy(ItemStack value) {
            return value == null ? ItemStack.EMPTY : value.copy();
        }
    };
    public static final EntityDataSerializer<Boolean> BOOLEAN = EntityDataSerializer.forValueType(
        StreamCodec.of(FriendlyByteBuf::writeBoolean, FriendlyByteBuf::readBoolean)
    );
    public static final EntityDataSerializer<Rotations> ROTATIONS = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, r) -> {
                buf.writeFloat(r.x());
                buf.writeFloat(r.y());
                buf.writeFloat(r.z());
            },
            buf -> new Rotations(buf.readFloat(), buf.readFloat(), buf.readFloat())
        )
    );
    public static final EntityDataSerializer<BlockPos> BLOCK_POS = EntityDataSerializer.forValueType(
        StreamCodec.of(FriendlyByteBuf::writeBlockPos, FriendlyByteBuf::readBlockPos)
    );
    public static final EntityDataSerializer<Optional<BlockPos>> OPTIONAL_BLOCK_POS = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, opt) -> {
                if (opt != null && opt.isPresent()) {
                    buf.writeBoolean(true);
                    buf.writeBlockPos(opt.get());
                } else {
                    buf.writeBoolean(false);
                }
            },
            buf -> buf.readBoolean() ? Optional.of(buf.readBlockPos()) : Optional.empty()
        )
    );
    public static final EntityDataSerializer<Direction> DIRECTION = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, d) -> buf.writeVarInt(d.get3DDataValue()),
            buf -> Direction.from3DDataValue(buf.readVarInt())
        )
    );
    public static final EntityDataSerializer<Optional<UUID>> OPTIONAL_LIVING_ENTITY_REFERENCE = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, opt) -> {
                if (opt != null && opt.isPresent()) {
                    buf.writeBoolean(true);
                    buf.writeUUID(opt.get());
                } else {
                    buf.writeBoolean(false);
                }
            },
            buf -> buf.readBoolean() ? Optional.of(buf.readUUID()) : Optional.empty()
        )
    );
    public static final EntityDataSerializer<BlockState> BLOCK_STATE = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, s) -> buf.writeVarInt(Block.getId(s)),
            buf -> Block.stateById(buf.readVarInt())
        )
    );
    public static final EntityDataSerializer<Optional<BlockState>> OPTIONAL_BLOCK_STATE = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, opt) -> buf.writeVarInt(opt != null && opt.isPresent() ? Block.getId(opt.get()) : 0),
            buf -> {
                int id = buf.readVarInt();
                return id == 0 ? Optional.empty() : Optional.of(Block.stateById(id));
            }
        )
    );
    public static final EntityDataSerializer<ParticleOptions> PARTICLE = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, v) -> {
                ParticleOptions p = v != null ? v : ColorParticleOption.create(ParticleTypes.ENTITY_EFFECT, -1);
                p.writeToNetwork(buf);
            },
            buf -> {
                int id = buf.readVarInt();
                if (id == ParticleTypes.ENTITY_EFFECT.id()) {
                    return ColorParticleOption.create(ParticleTypes.ENTITY_EFFECT, buf.readInt());
                }
                if (id == ParticleTypes.EFFECT.id()) {
                    return net.minecraft.core.particles.SpellParticleOption.create(ParticleTypes.EFFECT, buf.readInt(), buf.readFloat());
                }
                throw new UnsupportedOperationException("Unsupported particle id " + id);
            }
        )
    );
    public static final EntityDataSerializer<List<ParticleOptions>> PARTICLES = new EntityDataSerializer<>() {
        @Override
        public StreamCodec<? super RegistryFriendlyByteBuf, List<ParticleOptions>> codec() {
            return StreamCodec.of(
                (buf, list) -> {
                    if (list == null || list.isEmpty()) {
                        buf.writeVarInt(0);
                        return;
                    }
                    buf.writeVarInt(list.size());
                    for (ParticleOptions p : list) {
                        (p != null ? p : ColorParticleOption.create(ParticleTypes.ENTITY_EFFECT, -1)).writeToNetwork(buf);
                    }
                },
                buf -> {
                    int n = buf.readVarInt();
                    if (n == 0) return List.of();
                    List<ParticleOptions> out = new ArrayList<>(n);
                    for (int i = 0; i < n; i++) {
                        out.add(PARTICLE.codec().decode(buf));
                    }
                    return List.copyOf(out);
                }
            );
        }

        @Override
        public List<ParticleOptions> copy(List<ParticleOptions> value) {
            return value == null ? List.of() : List.copyOf(value);
        }
    };
    public static final EntityDataSerializer<int[]> VILLAGER_DATA = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, v) -> {
                buf.writeVarInt(v[0]);
                buf.writeVarInt(v[1]);
                buf.writeVarInt(v[2]);
            },
            buf -> new int[]{buf.readVarInt(), buf.readVarInt(), buf.readVarInt()}
        )
    );
    public static final EntityDataSerializer<OptionalInt> OPTIONAL_UNSIGNED_INT = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, opt) -> buf.writeVarInt(opt == null || opt.isEmpty() ? 0 : opt.getAsInt() + 1),
            buf -> {
                int v = buf.readVarInt();
                return v == 0 ? OptionalInt.empty() : OptionalInt.of(v - 1);
            }
        )
    );
    public static final EntityDataSerializer<Pose> POSE = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, p) -> buf.writeVarInt(p.id()),
            buf -> Pose.STREAM_CODEC.decode(buf.unwrap())
        )
    );
    public static final EntityDataSerializer<Integer> CAT_VARIANT = varIntId();
    public static final EntityDataSerializer<Integer> CAT_SOUND_VARIANT = varIntId();
    public static final EntityDataSerializer<Integer> COW_VARIANT = varIntId();
    public static final EntityDataSerializer<Integer> COW_SOUND_VARIANT = varIntId();
    public static final EntityDataSerializer<Integer> WOLF_VARIANT = varIntId();
    public static final EntityDataSerializer<Integer> WOLF_SOUND_VARIANT = varIntId();
    public static final EntityDataSerializer<Integer> FROG_VARIANT = varIntId();
    public static final EntityDataSerializer<Integer> PIG_VARIANT = varIntId();
    public static final EntityDataSerializer<Integer> PIG_SOUND_VARIANT = varIntId();
    public static final EntityDataSerializer<Integer> CHICKEN_VARIANT = varIntId();
    public static final EntityDataSerializer<Integer> CHICKEN_SOUND_VARIANT = varIntId();
    public static final EntityDataSerializer<Integer> ZOMBIE_NAUTILUS_VARIANT = varIntId();
    public static final EntityDataSerializer<Optional<GlobalPos>> OPTIONAL_GLOBAL_POS = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, opt) -> {
                if (opt != null && opt.isPresent() && opt.get() != null) {
                    GlobalPos gp = opt.get();
                    buf.writeBoolean(true);
                    buf.writeIdentifier(gp.dimension() != null ? gp.dimension().location() : Identifier.withDefaultNamespace("overworld"));
                    buf.writeBlockPos(gp.pos() != null ? gp.pos() : BlockPos.ZERO);
                } else {
                    buf.writeBoolean(false);
                }
            },
            buf -> buf.readBoolean()
                ? Optional.of(GlobalPos.of(
                    ResourceKey.create(ResourceKey.createRegistryKey(Identifier.withDefaultNamespace("dimension")), buf.readIdentifier()),
                    buf.readBlockPos()))
                : Optional.empty()
        )
    );
    public static final EntityDataSerializer<Integer> PAINTING_VARIANT = varIntId();
    public static final EntityDataSerializer<Integer> SNIFFER_STATE = varIntId();
    public static final EntityDataSerializer<Integer> ARMADILLO_STATE = varIntId();
    public static final EntityDataSerializer<Integer> COPPER_GOLEM_STATE = varIntId();
    public static final EntityDataSerializer<Integer> WEATHERING_COPPER_STATE = varIntId();
    public static final EntityDataSerializer<float[]> VECTOR3 = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, v) -> { buf.writeFloat(v[0]); buf.writeFloat(v[1]); buf.writeFloat(v[2]); },
            buf -> new float[]{buf.readFloat(), buf.readFloat(), buf.readFloat()}
        )
    );
    public static final EntityDataSerializer<float[]> QUATERNION = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, v) -> { buf.writeFloat(v[0]); buf.writeFloat(v[1]); buf.writeFloat(v[2]); buf.writeFloat(v[3]); },
            buf -> new float[]{buf.readFloat(), buf.readFloat(), buf.readFloat(), buf.readFloat()}
        )
    );
    public static final EntityDataSerializer<Object> RESOLVABLE_PROFILE = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, v) -> {
                if (v instanceof GameProfile gp) {
                    buf.writeBoolean(true); // Either.left(GameProfile)
                    buf.writeUUID(gp.id() != null ? gp.id() : new UUID(0L, 0L));
                    buf.writeUtf(gp.name() != null ? gp.name() : "", 16);
                    var props = gp.properties() != null ? gp.properties().values() : List.<Property>of();
                    buf.writeVarInt(props.size());
                    for (Property p : props) {
                        buf.writeUtf(p.name(), 64);
                        buf.writeUtf(p.value(), 32767);
                        buf.writeBoolean(p.hasSignature());
                        if (p.hasSignature()) buf.writeUtf(p.signature(), 1024);
                    }
                } else {
                    // Either.right(ResolvableProfile.Partial.EMPTY)
                    buf.writeBoolean(false);
                    buf.writeBoolean(false); // Optional<String> name
                    buf.writeBoolean(false); // Optional<UUID> id
                    buf.writeVarInt(0);      // PropertyMap properties
                }
                // PlayerSkin.Patch.EMPTY: 4 empty Optionals (body, cape, elytra, model)
                buf.writeBoolean(false);
                buf.writeBoolean(false);
                buf.writeBoolean(false);
                buf.writeBoolean(false);
            },
            buf -> {
                throw new UnsupportedOperationException("Unsupported EntityDataSerializer decode: RESOLVABLE_PROFILE");
            }
        )
    );
    public static final EntityDataSerializer<HumanoidArm> HUMANOID_ARM = EntityDataSerializer.forValueType(
        StreamCodec.of(
            (buf, arm) -> buf.writeVarInt(arm.getId()),
            buf -> HumanoidArm.STREAM_CODEC.decode(buf.unwrap())
        )
    );
    public static final EntityDataSerializer<Integer> DYE_COLOR = varIntId();

    private static EntityDataSerializer<Integer> varIntId() {
        return EntityDataSerializer.forValueType(StreamCodec.of(FriendlyByteBuf::writeVarInt, FriendlyByteBuf::readVarInt));
    }

    public static void registerSerializer(EntityDataSerializer<?> serializer) {
        SERIALIZERS.add(serializer);
    }

    public static EntityDataSerializer<?> getSerializer(int id) {
        return (id >= 0 && id < SERIALIZERS.size()) ? SERIALIZERS.get(id) : null;
    }

    public static int getSerializedId(EntityDataSerializer<?> serializer) {
        return SERIALIZERS.indexOf(serializer);
    }

    static {
        registerSerializer(BYTE);                              // 0
        registerSerializer(INT);                               // 1
        registerSerializer(LONG);                              // 2
        registerSerializer(FLOAT);                             // 3
        registerSerializer(STRING);                            // 4
        registerSerializer(COMPONENT);                         // 5
        registerSerializer(OPTIONAL_COMPONENT);                // 6
        registerSerializer(ITEM_STACK);                        // 7
        registerSerializer(BOOLEAN);                           // 8
        registerSerializer(ROTATIONS);                         // 9
        registerSerializer(BLOCK_POS);                         // 10
        registerSerializer(OPTIONAL_BLOCK_POS);                // 11
        registerSerializer(DIRECTION);                         // 12
        registerSerializer(OPTIONAL_LIVING_ENTITY_REFERENCE);  // 13
        registerSerializer(BLOCK_STATE);                       // 14
        registerSerializer(OPTIONAL_BLOCK_STATE);              // 15
        registerSerializer(PARTICLE);                          // 16
        registerSerializer(PARTICLES);                         // 17
        registerSerializer(VILLAGER_DATA);                     // 18
        registerSerializer(OPTIONAL_UNSIGNED_INT);             // 19
        registerSerializer(POSE);                              // 20
        registerSerializer(CAT_VARIANT);                       // 21
        registerSerializer(CAT_SOUND_VARIANT);                 // 22
        registerSerializer(COW_VARIANT);                       // 23
        registerSerializer(COW_SOUND_VARIANT);                 // 24
        registerSerializer(WOLF_VARIANT);                      // 25
        registerSerializer(WOLF_SOUND_VARIANT);                // 26
        registerSerializer(FROG_VARIANT);                      // 27
        registerSerializer(PIG_VARIANT);                       // 28
        registerSerializer(PIG_SOUND_VARIANT);                 // 29
        registerSerializer(CHICKEN_VARIANT);                   // 30
        registerSerializer(CHICKEN_SOUND_VARIANT);             // 31
        registerSerializer(ZOMBIE_NAUTILUS_VARIANT);           // 32
        registerSerializer(OPTIONAL_GLOBAL_POS);               // 33
        registerSerializer(PAINTING_VARIANT);                  // 34
        registerSerializer(SNIFFER_STATE);                     // 35
        registerSerializer(ARMADILLO_STATE);                   // 36
        registerSerializer(COPPER_GOLEM_STATE);                // 37
        registerSerializer(WEATHERING_COPPER_STATE);           // 38
        registerSerializer(VECTOR3);                           // 39
        registerSerializer(QUATERNION);                        // 40
        registerSerializer(RESOLVABLE_PROFILE);                // 41
        registerSerializer(HUMANOID_ARM);                      // 42
        registerSerializer(DYE_COLOR);                         // 43
    }

    private EntityDataSerializers() {}
}
