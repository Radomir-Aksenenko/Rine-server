import java.io.BufferedOutputStream;
import java.io.DataOutputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.function.Function;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.HolderSet;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.tags.BlockTags;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.BiomeManager;
import net.minecraft.world.level.biome.BiomeResolver;
import net.minecraft.world.level.biome.BiomeSource;
import net.minecraft.world.level.biome.Biomes;
import net.minecraft.world.level.biome.CheckerboardColumnBiomeSource;
import net.minecraft.world.level.biome.Climate;
import net.minecraft.world.level.biome.FixedBiomeSource;
import net.minecraft.world.level.biome.MultiNoiseBiomeSource;
import net.minecraft.world.level.biome.MultiNoiseBiomeSourceParameterLists;
import net.minecraft.world.level.biome.TheEndBiomeSource;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.Property;
import net.minecraft.world.level.chunk.CarvingMask;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.chunk.UpgradeData;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.levelgen.Aquifer;
import net.minecraft.world.level.levelgen.Beardifier;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator;
import net.minecraft.world.level.levelgen.NoiseChunk;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.levelgen.NoiseSettings;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.RandomSupport;
import net.minecraft.world.level.levelgen.WorldGenerationContext;
import net.minecraft.world.level.levelgen.WorldgenRandom;
import net.minecraft.world.level.levelgen.blending.Blender;
import net.minecraft.world.level.levelgen.carver.WorldCarver;
import net.minecraft.world.level.levelgen.densityfunction.DensityVolume;
import net.minecraft.world.level.levelgen.densityfunction.SamplerContext;
import net.minecraft.world.level.levelgen.synth.NormalNoise;

/**
 * Multi-dimension and multi-preset golden generator against Vanilla 26.3 server-26.3.jar.
 * Covers Nether (all 5 biomes + nether_cave), The End (main island + void + all outer biomes),
 * Amplified, LargeBiomes, Caves, FloatingIslands, SingleBiomeSurface (desert), and Checkerboard custom.
 */
public class MultiDimGolden {
    static final long SEED = 1592598566L;

    static Method parametersMethod;
    static Field indexField;
    static Field lastResultField;
    static Method createFluidPicker;
    static Method doFill;
    static Method applyCarvingMask;

    static String blockName(BlockState s) {
        StringBuilder sb = new StringBuilder(BuiltInRegistries.BLOCK.getKey(s.getBlock()).toString());
        if (!s.getProperties().isEmpty()) {
            sb.append('[');
            boolean first = true;
            for (Property<?> p : s.getProperties()) {
                if (!first) sb.append(',');
                first = false;
                sb.append(p.getName()).append('=').append(propValue(s, p));
            }
            sb.append(']');
        }
        return sb.toString();
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    static String propValue(BlockState s, Property p) {
        return p.getName((Comparable) s.getValue(p));
    }

    static String biomeName(Holder<Biome> h) {
        return h.unwrapKey().orElseThrow().identifier().toString();
    }

    static PalettedContainerFactory biomeFactory(HolderLookup.Provider registries) {
        HolderLookup.RegistryLookup<Biome> biomes = registries.lookupOrThrow(Registries.BIOME);
        List<Holder<Biome>> all = new ArrayList<>();
        biomes.listElements().forEach(all::add);
        Map<Holder<Biome>, Integer> ids = new java.util.IdentityHashMap<>();
        for (int i = 0; i < all.size(); i++) ids.put(all.get(i), i);
        net.minecraft.core.IdMap<Holder<Biome>> idMap = new net.minecraft.core.IdMap<>() {
            @Override public int getId(Holder<Biome> value) { Integer i = ids.get(value); return i == null ? -1 : i; }
            @Override public Holder<Biome> byId(int id) { return id >= 0 && id < all.size() ? all.get(id) : null; }
            @Override public int size() { return all.size(); }
            @Override public java.util.Iterator<Holder<Biome>> iterator() { return all.iterator(); }
        };
        net.minecraft.world.level.chunk.Strategy<BlockState> blockStrategy =
            net.minecraft.world.level.chunk.Strategy.createForBlockStates(Block.BLOCK_STATE_REGISTRY);
        net.minecraft.world.level.chunk.Strategy<Holder<Biome>> biomeStrategy =
            net.minecraft.world.level.chunk.Strategy.createForBiomes(idMap);
        Holder<Biome> plains = biomes.getOrThrow(Biomes.PLAINS);
        return new PalettedContainerFactory(blockStrategy, Blocks.AIR.defaultBlockState(), null, biomeStrategy, plains, null);
    }

    static void resetRTree(BiomeSource src) {
        if (!(src instanceof MultiNoiseBiomeSource mn)) return;
        try {
            Object list = parametersMethod.invoke(mn);
            Object index = indexField.get(list);
            Object tl = lastResultField.get(index);
            ((ThreadLocal<?>) tl).remove();
        } catch (ReflectiveOperationException e) {
            throw new RuntimeException(e);
        }
    }

    static BiomeResolver pure(BiomeSource src, BiomeResolver inner) {
        if (!(src instanceof MultiNoiseBiomeSource)) return inner;
        return (qx, qy, qz) -> {
            resetRTree(src);
            return inner.getNoiseBiome(qx, qy, qz);
        };
    }

    static class WorldCtx {
        String name;
        int minY;
        int height;
        BiomeSource biomeSource;
        RandomState rs;
        NoiseGeneratorSettings settings;
        NoiseBasedChunkGenerator gen;
        PalettedContainerFactory factory;
        Aquifer.FluidPicker fluidPicker;
        Map<Long, ProtoChunk> biomeCache = new HashMap<>();

        ProtoChunk fillBiomes(int cx, int cz) {
            ProtoChunk chunk = new ProtoChunk(new ChunkPos(cx, cz), UpgradeData.EMPTY, LevelHeightAccessor.create(minY, height), factory, null);
            Climate.Sampler sampler = rs.createClimateSampler(SamplerContext.builder().enableCaches().build());
            BiomeResolver inner = biomeSource.createResolverForChunk(sampler, cx * 4, minY >> 2, cz * 4, 4, height >> 2, 4);
            chunk.fillBiomesFromNoise(pure(biomeSource, inner));
            chunk.setPersistedStatus(ChunkStatus.BIOMES);
            return chunk;
        }

        ProtoChunk neighbour(int cx, int cz) {
            long key = ((long) cx << 32) ^ (cz & 0xffffffffL);
            return biomeCache.computeIfAbsent(key, k -> fillBiomes(cx, cz));
        }

        ChunkDump runChunk(int cx, int cz) throws Exception {
            ProtoChunk chunk = fillBiomes(cx, cz);
            BiomeResolver region = (qx, qy, qz) -> {
                int ncx = Math.floorDiv(qx, 4);
                int ncz = Math.floorDiv(qz, 4);
                ProtoChunk nc = (ncx == cx && ncz == cz) ? chunk : neighbour(ncx, ncz);
                return nc.getNoiseBiome(qx, qy, qz);
            };
            BiomeManager biomeManager = new BiomeManager(region, BiomeManager.obfuscateSeed(SEED));
            NoiseSettings ns = settings.noiseSettings().clampToHeightAccessor(chunk.getHeightAccessorForGeneration());
            DensityVolume vol = new DensityVolume(16, ns.height(), 16, cx * 16, ns.minY(), cz * 16);
            NoiseChunk noiseChunk = new NoiseChunk(rs, Beardifier.EMPTY, settings, fluidPicker, Blender.empty(), vol);
            try {
                doFill.invoke(gen, noiseChunk, chunk);
                WorldGenerationContext wgCtx = new WorldGenerationContext(gen, chunk.getHeightAccessorForGeneration());
                rs.surfaceSystem().buildSurface(rs, biomeManager, wgCtx, chunk, noiseChunk, settings.materialRule().value(), null);

                // Carvers step (matches NoiseBasedChunkGenerator.generateCarvers)
                int maskMinY = wgCtx.getMinGenY() + 1;
                int maskMaxY = wgCtx.getMinGenY() + wgCtx.getGenDepth() - 1 - 7;
                if (maskMaxY >= maskMinY) {
                    CarvingMask mask = new CarvingMask(maskMinY, maskMaxY);
                    BiomeResolver uncached = pure(biomeSource, biomeSource.createUncachedResolver(rs));
                    WorldgenRandom random = new WorldgenRandom(new LegacyRandomSource(RandomSupport.generateUniqueSeed()));
                    ChunkPos pos = new ChunkPos(cx, cz);
                    for (int dx = -8; dx <= 8; dx++) {
                        for (int dz = -8; dz <= 8; dz++) {
                            ChunkPos sourcePos = new ChunkPos(cx + dx, cz + dz);
                            Holder<Biome> b = uncached.getNoiseBiome(sourcePos.getMinBlockX() >> 2, 0, sourcePos.getMinBlockZ() >> 2);
                            int index = 0;
                            for (Holder<WorldCarver> ch : gen.getBiomeGenerationSettings(b).getCarvers()) {
                                WorldCarver carver = ch.value();
                                random.setLargeFeatureSeed(rs.seed() + index, sourcePos.x(), sourcePos.z());
                                if (carver.isStartChunk(random)) {
                                    carver.carve(wgCtx, random, pos, sourcePos, mask);
                                }
                                index++;
                            }
                        }
                    }
                    if (!mask.isEmpty()) {
                        BiomeManager correct = biomeManager.withDifferentSource(uncached);
                        Function<BlockPos, Holder<Biome>> getter = correct::getBiome;
                        applyCarvingMask.invoke(gen, chunk, mask, rs, settings.materialRule().value(), wgCtx, noiseChunk, getter, null);
                    }
                }
            } finally {
                noiseChunk.close();
            }

            ChunkDump d = new ChunkDump();
            d.cx = cx;
            d.cz = cz;
            Map<String, Integer> bidx = new LinkedHashMap<>();
            d.blocks = new int[height * 256];
            for (int y = minY; y < minY + height; y++) {
                for (int z = 0; z < 16; z++) {
                    for (int x = 0; x < 16; x++) {
                        String nm = blockName(chunk.getBlockState(new BlockPos(cx * 16 + x, y, cz * 16 + z)));
                        Integer i = bidx.get(nm);
                        if (i == null) { i = bidx.size(); bidx.put(nm, i); }
                        d.blocks[((y - minY) * 16 + z) * 16 + x] = i;
                    }
                }
            }
            d.blockPalette = new ArrayList<>(bidx.keySet());

            Map<String, Integer> midx = new LinkedHashMap<>();
            d.biomes = new int[(height / 4) * 16];
            for (int qy = 0; qy < height / 4; qy++) {
                for (int qz = 0; qz < 4; qz++) {
                    for (int qx = 0; qx < 4; qx++) {
                        String nm = biomeName(chunk.getNoiseBiome(cx * 4 + qx, (minY >> 2) + qy, cz * 4 + qz));
                        Integer i = midx.get(nm);
                        if (i == null) { i = midx.size(); midx.put(nm, i); }
                        d.biomes[(qy * 4 + qz) * 4 + qx] = i;
                    }
                }
            }
            d.biomePalette = new ArrayList<>(midx.keySet());
            return d;
        }
    }

    static class ChunkDump {
        int cx, cz;
        List<String> blockPalette;
        List<String> biomePalette;
        int[] blocks;
        int[] biomes;
    }

    static void writeStrings(DataOutputStream dos, List<String> strings) throws IOException {
        dos.writeInt(strings.size());
        for (String s : strings) {
            byte[] b = s.getBytes(StandardCharsets.UTF_8);
            dos.writeShort(b.length);
            dos.write(b);
        }
    }

    static WorldCtx makeCtx(
        String name,
        int minY,
        int height,
        BiomeSource biomeSource,
        Holder<NoiseGeneratorSettings> settingsHolder,
        HolderLookup.RegistryLookup<NormalNoise> noises,
        PalettedContainerFactory factory
    ) throws Exception {
        WorldCtx c = new WorldCtx();
        c.name = name;
        c.minY = minY;
        c.height = height;
        c.biomeSource = biomeSource;
        c.settings = settingsHolder.value();
        c.rs = RandomState.create(noises, SEED, c.settings);
        c.gen = new NoiseBasedChunkGenerator(biomeSource, settingsHolder);
        c.factory = factory;
        c.fluidPicker = (Aquifer.FluidPicker) createFluidPicker.invoke(null, c.settings);
        return c;
    }

    public static void main(String[] args) throws Exception {
        Path outFile = Path.of(args[0]);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();

        HolderLookup.Provider registries = VanillaRegistries.createWorldLookup();
        // Bind #minecraft:uncarvable (bedrock) for applyCarvingMask.
        Holder.Reference<Block> bedrock = (Holder.Reference<Block>) BuiltInRegistries.BLOCK.wrapAsHolder(Blocks.BEDROCK);
        Method bindTags = Holder.Reference.class.getDeclaredMethod("bindTags", java.util.Collection.class);
        bindTags.setAccessible(true);
        bindTags.invoke(bedrock, List.of(BlockTags.UNCARVABLE));

        parametersMethod = MultiNoiseBiomeSource.class.getDeclaredMethod("parameters");
        parametersMethod.setAccessible(true);
        Class<?> plClass = Class.forName("net.minecraft.world.level.biome.Climate$ParameterList");
        indexField = plClass.getDeclaredField("index");
        indexField.setAccessible(true);
        Class<?> rtClass = Class.forName("net.minecraft.world.level.biome.Climate$RTree");
        lastResultField = rtClass.getDeclaredField("lastResult");
        lastResultField.setAccessible(true);
        createFluidPicker = NoiseBasedChunkGenerator.class.getDeclaredMethod("createFluidPicker", NoiseGeneratorSettings.class);
        createFluidPicker.setAccessible(true);
        doFill = NoiseBasedChunkGenerator.class.getDeclaredMethod("doFill", NoiseChunk.class, ChunkAccess.class);
        doFill.setAccessible(true);
        for (Method m : NoiseBasedChunkGenerator.class.getDeclaredMethods()) {
            if (m.getName().equals("applyCarvingMask")) applyCarvingMask = m;
        }
        applyCarvingMask.setAccessible(true);

        HolderLookup.RegistryLookup<NormalNoise> noises = registries.lookupOrThrow(Registries.NOISE);
        HolderLookup.RegistryLookup<NoiseGeneratorSettings> settingsReg = registries.lookupOrThrow(Registries.NOISE_SETTINGS);
        HolderLookup.RegistryLookup<Biome> biomeReg = registries.lookupOrThrow(Registries.BIOME);
        var paramReg = registries.lookupOrThrow(Registries.MULTI_NOISE_BIOME_SOURCE_PARAMETER_LIST);
        PalettedContainerFactory factory = biomeFactory(registries);

        MultiNoiseBiomeSource owBiomes = MultiNoiseBiomeSource.createFromPreset(paramReg.getOrThrow(MultiNoiseBiomeSourceParameterLists.OVERWORLD));
        MultiNoiseBiomeSource netherBiomes = MultiNoiseBiomeSource.createFromPreset(paramReg.getOrThrow(MultiNoiseBiomeSourceParameterLists.NETHER));
        TheEndBiomeSource endBiomes = TheEndBiomeSource.create(biomeReg);
        FixedBiomeSource desertBiomes = new FixedBiomeSource(biomeReg.getOrThrow(Biomes.DESERT));
        CheckerboardColumnBiomeSource checkerBiomes = new CheckerboardColumnBiomeSource(
            HolderSet.direct(
                biomeReg.getOrThrow(Biomes.PLAINS),
                biomeReg.getOrThrow(Biomes.DESERT),
                biomeReg.getOrThrow(Biomes.BADLANDS)
            ),
            2
        );

        WorldCtx netherCtx = makeCtx("nether", 0, 256, netherBiomes, settingsReg.getOrThrow(NoiseGeneratorSettings.NETHER), noises, factory);
        // Find chunks covering all 5 Nether biomes
        List<int[]> netherChunks = new ArrayList<>();
        netherChunks.add(new int[]{0, 0});
        netherChunks.add(new int[]{5, -3});
        Set<String> seenNether = new HashSet<>();
        BiomeResolver nRes = pure(netherBiomes, netherBiomes.createUncachedResolver(netherCtx.rs));
        for (int cx = -60; cx <= 60 && seenNether.size() < 5; cx += 4) {
            for (int cz = -60; cz <= 60 && seenNether.size() < 5; cz += 4) {
                String b = biomeName(nRes.getNoiseBiome(cx * 4, 16, cz * 4));
                if (seenNether.add(b)) {
                    netherChunks.add(new int[]{cx, cz});
                    System.out.println("nether pick " + b + " @ " + cx + "," + cz);
                }
            }
        }

        WorldCtx endCtx = makeCtx("end", 0, 256, endBiomes, settingsReg.getOrThrow(NoiseGeneratorSettings.END), noises, factory);
        List<int[]> endChunks = new ArrayList<>();
        endChunks.add(new int[]{0, 0});
        endChunks.add(new int[]{2, 2});
        endChunks.add(new int[]{15, 0});
        Set<String> seenEnd = new HashSet<>();
        BiomeResolver eRes = endBiomes.createUncachedResolver(endCtx.rs);
        for (int cx = 64; cx <= 140 && seenEnd.size() < 4; cx += 3) {
            for (int cz = -40; cz <= 40 && seenEnd.size() < 4; cz += 3) {
                String b = biomeName(eRes.getNoiseBiome(cx * 4, 16, cz * 4));
                if (!b.equals("minecraft:the_end") && seenEnd.add(b)) {
                    endChunks.add(new int[]{cx, cz});
                    System.out.println("end pick " + b + " @ " + cx + "," + cz);
                }
            }
        }

        record Case(WorldCtx ctx, List<int[]> chunks) {}
        List<Case> cases = List.of(
            new Case(netherCtx, netherChunks),
            new Case(endCtx, endChunks),
            new Case(makeCtx("amplified", -64, 384, owBiomes, settingsReg.getOrThrow(NoiseGeneratorSettings.AMPLIFIED), noises, factory), List.of(new int[]{0, 0}, new int[]{5, -3})),
            new Case(makeCtx("large_biomes", -64, 384, owBiomes, settingsReg.getOrThrow(NoiseGeneratorSettings.LARGE_BIOMES), noises, factory), List.of(new int[]{0, 0}, new int[]{5, -3})),
            new Case(makeCtx("caves", -64, 384, owBiomes, settingsReg.getOrThrow(NoiseGeneratorSettings.CAVES), noises, factory), List.of(new int[]{0, 0}, new int[]{5, -3})),
            new Case(makeCtx("floating_islands", -64, 384, owBiomes, settingsReg.getOrThrow(NoiseGeneratorSettings.FLOATING_ISLANDS), noises, factory), List.of(new int[]{0, 0}, new int[]{5, -3})),
            new Case(makeCtx("single_biome_desert", -64, 384, desertBiomes, settingsReg.getOrThrow(NoiseGeneratorSettings.OVERWORLD), noises, factory), List.of(new int[]{0, 0}, new int[]{5, -3})),
            new Case(makeCtx("checkerboard_custom", -64, 384, checkerBiomes, settingsReg.getOrThrow(NoiseGeneratorSettings.OVERWORLD), noises, factory), List.of(new int[]{0, 0}, new int[]{3, -2}))
        );

        try (DataOutputStream dos = new DataOutputStream(new BufferedOutputStream(new FileOutputStream(outFile.toFile())))) {
            dos.writeLong(SEED);
            dos.writeInt(cases.size());
            for (Case c : cases) {
                byte[] nameBytes = c.ctx.name.getBytes(StandardCharsets.UTF_8);
                dos.writeShort(nameBytes.length);
                dos.write(nameBytes);
                dos.writeInt(c.ctx.minY);
                dos.writeInt(c.ctx.height);
                dos.writeInt(c.chunks.size());
                for (int[] cc : c.chunks) {
                    ChunkDump d = c.ctx.runChunk(cc[0], cc[1]);
                    System.out.println(c.ctx.name + " (" + d.cx + "," + d.cz + ") blocks_pal=" + d.blockPalette.size() + " biomes=" + d.biomePalette);
                    dos.writeInt(d.cx);
                    dos.writeInt(d.cz);
                    writeStrings(dos, d.blockPalette);
                    writeStrings(dos, d.biomePalette);
                    dos.writeInt(d.blocks.length);
                    for (int v : d.blocks) dos.writeShort(v);
                    dos.writeInt(d.biomes.length);
                    for (int v : d.biomes) dos.writeShort(v);
                }
            }
        }
        System.out.println("Wrote " + outFile);
    }
}
