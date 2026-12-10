import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.function.Predicate;
import net.minecraft.SharedConstants;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.BiomeSource;
import net.minecraft.world.level.biome.Climate;
import net.minecraft.world.level.biome.MultiNoiseBiomeSource;
import net.minecraft.world.level.biome.MultiNoiseBiomeSourceParameterList;
import net.minecraft.world.level.biome.MultiNoiseBiomeSourceParameterLists;
import net.minecraft.world.level.biome.TheEndBiomeSource;
import net.minecraft.world.level.chunk.ChunkGenerator;
import net.minecraft.world.level.chunk.ChunkGeneratorStructureState;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.WorldgenRandom;
import net.minecraft.world.level.levelgen.densityfunction.SamplerContext;
import net.minecraft.world.level.levelgen.structure.BoundingBox;
import net.minecraft.world.level.levelgen.structure.Structure;
import net.minecraft.world.level.levelgen.structure.StructurePiece;
import net.minecraft.world.level.levelgen.structure.StructureSet;
import net.minecraft.world.level.levelgen.structure.StructureStart;
import net.minecraft.world.level.levelgen.structure.placement.RandomSpreadStructurePlacement;
import net.minecraft.world.level.levelgen.structure.placement.StructurePlacement;
import net.minecraft.world.level.levelgen.structure.templatesystem.StructureTemplateManager;
import net.minecraft.world.level.storage.LevelStorageSource;

/**
 * Generates golden vanilla 26.3 Nether and The End structure placement and
 * structure start outputs (Fortress, Bastion Remnant, Nether Fossil, Ruined Portal,
 * and End City) against server-26.3.jar.
 *
 * Usage: java -cp <jars> MultiDimStructureGolden <out-json>
 */
public class MultiDimStructureGolden {
    static final long[] SEEDS = {1592598566L, 12345L};
    static final int NETHER_PLACE_RANGE = 64;
    static final int NETHER_START_RANGE = 40;
    static final int END_PLACE_MIN_X = 64;
    static final int END_PLACE_MAX_X = 128;
    static final int END_PLACE_RANGE_Z = 64;

    record StartRecord(int cx, int cz, String structure, List<int[]> pieceBoxes) {}

    static StartRecord generateForSet(
        StructureSet set,
        RegistryAccess.Frozen lookup,
        ChunkGenerator gen,
        BiomeSource biomeSource,
        RandomState rs,
        StructureTemplateManager templates,
        long seed,
        ChunkPos cp,
        LevelHeightAccessor heightAccessor,
        ResourceKey<Level> dimKey
    ) {
        Climate.Sampler climate = rs.createClimateSampler(SamplerContext.builder().enableCaches().build());
        List<StructureSet.StructureSelectionEntry> structures = set.structures();
        Predicate<Holder<Biome>> biomePredicate;

        if (structures.size() == 1) {
            Holder<Structure> h = structures.get(0).structure();
            biomePredicate = h.value().biomes()::contains;
            StructureStart start = h.value().generate(
                h, dimKey, lookup, gen, biomeSource, climate, rs, templates, seed, cp, 0, heightAccessor, biomePredicate
            );
            if (start.isValid()) {
                return toRecord(cp, h, start);
            }
            return new StartRecord(cp.x(), cp.z(), null, List.of());
        }

        ArrayList<StructureSet.StructureSelectionEntry> options = new ArrayList<>(structures);
        WorldgenRandom random = new WorldgenRandom(new LegacyRandomSource(0L));
        random.setLargeFeatureSeed(seed, cp.x(), cp.z());
        int total = 0;
        for (StructureSet.StructureSelectionEntry opt : options) {
            total += opt.weight();
        }
        while (!options.isEmpty()) {
            int choice = random.nextInt(total);
            int idx = 0;
            for (StructureSet.StructureSelectionEntry opt : options) {
                choice -= opt.weight();
                if (choice < 0) break;
                idx++;
            }
            StructureSet.StructureSelectionEntry selected = options.get(idx);
            Holder<Structure> h = selected.structure();
            biomePredicate = h.value().biomes()::contains;
            StructureStart start = h.value().generate(
                h, dimKey, lookup, gen, biomeSource, climate, rs, templates, seed, cp, 0, heightAccessor, biomePredicate
            );
            if (start.isValid()) {
                return toRecord(cp, h, start);
            }
            options.remove(idx);
            total -= selected.weight();
        }
        return new StartRecord(cp.x(), cp.z(), null, List.of());
    }

    static StartRecord toRecord(ChunkPos cp, Holder<Structure> h, StructureStart start) {
        String id = h.unwrapKey().map(k -> k.identifier().toString()).orElse("unknown");
        List<int[]> boxes = new ArrayList<>();
        for (StructurePiece p : start.getPieces()) {
            BoundingBox bb = p.getBoundingBox();
            boxes.add(new int[]{bb.minX(), bb.minY(), bb.minZ(), bb.maxX(), bb.maxY(), bb.maxZ()});
        }
        return new StartRecord(cp.x(), cp.z(), id, boxes);
    }

    static void appendPlacements(
        StringBuilder sb,
        ChunkGeneratorStructureState state,
        int minCx, int maxCx, int minCz, int maxCz
    ) {
        List<Holder<StructureSet>> sets = new ArrayList<>(state.possibleStructureSets());
        sets.sort(Comparator.comparing(h -> h.unwrapKey().map(k -> k.identifier().toString()).orElse("")));
        sb.append("      \"placements\": {\n");
        for (int i = 0; i < sets.size(); i++) {
            Holder<StructureSet> h = sets.get(i);
            String id = h.unwrapKey().map(k -> k.identifier().toString()).orElse("unknown");
            StructurePlacement pl = h.value().placement();
            sb.append("        \"").append(id).append("\": [");
            if (pl instanceof RandomSpreadStructurePlacement) {
                boolean first = true;
                for (int cx = minCx; cx <= maxCx; cx++) {
                    for (int cz = minCz; cz <= maxCz; cz++) {
                        if (pl.isStructureChunk(state, cx, cz)) {
                            if (!first) sb.append(",");
                            first = false;
                            sb.append("[").append(cx).append(",").append(cz).append("]");
                        }
                    }
                }
            }
            sb.append("]").append(i + 1 < sets.size() ? ",\n" : "\n");
        }
        sb.append("      },\n");
    }

    static void appendStarts(StringBuilder sb, String key, List<StartRecord> records, boolean trailingComma) {
        sb.append("      \"").append(key).append("\": [\n");
        for (int i = 0; i < records.size(); i++) {
            StartRecord r = records.get(i);
            sb.append("        {\"cx\": ").append(r.cx).append(", \"cz\": ").append(r.cz).append(", \"structure\": ");
            if (r.structure == null) {
                sb.append("null");
            } else {
                sb.append("\"").append(r.structure).append("\"");
            }
            sb.append(", \"pieces\": [");
            for (int j = 0; j < r.pieceBoxes.size(); j++) {
                if (j > 0) sb.append(",");
                int[] b = r.pieceBoxes.get(j);
                sb.append("[").append(b[0]).append(",").append(b[1]).append(",").append(b[2])
                  .append(",").append(b[3]).append(",").append(b[4]).append(",").append(b[5]).append("]");
            }
            sb.append("]}").append(i + 1 < records.size() ? ",\n" : "\n");
        }
        sb.append("      ]").append(trailingComma ? ",\n" : "\n");
    }

    public static void main(String[] args) throws Exception {
        if (args.length < 1) {
            System.err.println("Usage: MultiDimStructureGolden <out-json>");
            System.exit(1);
        }
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();

        Path tmpDir = Files.createTempDirectory("rine-struct-golden");
        try (var packs = new MultiPackResourceManager(
                PackType.SERVER_DATA,
                List.of(ServerPacksSource.createVanillaPackSource().fullResources()));
             var storageAccess = LevelStorageSource.createDefault(tmpDir).createAccess("tmp")) {

            var layers = RegistryLayer.createRegistryAccess();
            var tags = TagLoader.loadTagsForExistingRegistries(packs, layers.getLayer(RegistryLayer.STATIC));
            var context = TagLoader.buildUpdatedLookups(layers.getAccessForLoading(RegistryLayer.WORLD), tags);
            RegistryAccess.Frozen lookup = RegistryDataLoader.load(packs, context, RegistryDataLoader.WORLD_REGISTRIES, Runnable::run).join();
            tags.forEach(tag -> tag.apply());
            RegistryAccess.Frozen fullAccess = layers.replaceFrom(RegistryLayer.WORLD, lookup).compositeAccess();

            StructureTemplateManager templates = new StructureTemplateManager(
                packs, storageAccess, DataFixers.getDataFixer(), BuiltInRegistries.BLOCK
            );

            HolderLookup.RegistryLookup<NoiseGeneratorSettings> settingsReg = lookup.lookupOrThrow(Registries.NOISE_SETTINGS);
            Holder<NoiseGeneratorSettings> netherSettings = settingsReg.getOrThrow(NoiseGeneratorSettings.NETHER);
            Holder<NoiseGeneratorSettings> endSettings = settingsReg.getOrThrow(NoiseGeneratorSettings.END);

            HolderLookup.RegistryLookup<MultiNoiseBiomeSourceParameterList> paramReg =
                lookup.lookupOrThrow(Registries.MULTI_NOISE_BIOME_SOURCE_PARAMETER_LIST);
            MultiNoiseBiomeSource netherBiomes = MultiNoiseBiomeSource.createFromPreset(
                paramReg.getOrThrow(MultiNoiseBiomeSourceParameterLists.NETHER)
            );
            TheEndBiomeSource endBiomes = TheEndBiomeSource.create(lookup.lookupOrThrow(Registries.BIOME));

            HolderLookup.RegistryLookup<StructureSet> setsReg = lookup.lookupOrThrow(Registries.STRUCTURE_SET);
            var noises = lookup.lookupOrThrow(Registries.NOISE);

            NoiseBasedChunkGenerator netherGen = new NoiseBasedChunkGenerator(netherBiomes, netherSettings);
            NoiseBasedChunkGenerator endGen = new NoiseBasedChunkGenerator(endBiomes, endSettings);
            LevelHeightAccessor netherHeight = LevelHeightAccessor.create(0, 256);
            LevelHeightAccessor endHeight = LevelHeightAccessor.create(0, 256);

            StringBuilder sb = new StringBuilder();
            sb.append("{\n");
            for (int si = 0; si < SEEDS.length; si++) {
                long seed = SEEDS[si];
                sb.append("  \"").append(seed).append("\": {\n");

                // Nether
                RandomState netherRs = RandomState.create(noises, seed, netherSettings.value());
                ChunkGeneratorStructureState netherState = ChunkGeneratorStructureState.createForNormal(
                    netherRs, seed, ChunkPos.ZERO, netherBiomes, setsReg
                );
                netherState.ensureStructuresGenerated();

                sb.append("    \"nether\": {\n");
                appendPlacements(sb, netherState, -NETHER_PLACE_RANGE, NETHER_PLACE_RANGE, -NETHER_PLACE_RANGE, NETHER_PLACE_RANGE);

                List<StartRecord> netherComplexStarts = new ArrayList<>();
                for (Holder<StructureSet> h : netherState.possibleStructureSets()) {
                    String id = h.unwrapKey().map(k -> k.identifier().toString()).orElse("");
                    if (!id.equals("minecraft:nether_complexes")) continue;
                    StructurePlacement pl = h.value().placement();
                    for (int cx = -NETHER_START_RANGE; cx <= NETHER_START_RANGE; cx++) {
                        for (int cz = -NETHER_START_RANGE; cz <= NETHER_START_RANGE; cz++) {
                            if (pl.isStructureChunk(netherState, cx, cz)) {
                                StartRecord rec = generateForSet(
                                    h.value(), fullAccess, netherGen, netherBiomes, netherRs,
                                    templates, seed, new ChunkPos(cx, cz), netherHeight, Level.NETHER
                                );
                                netherComplexStarts.add(rec);
                                System.out.println("nether seed=" + seed + " (" + cx + "," + cz + ") -> "
                                    + rec.structure + " pieces=" + rec.pieceBoxes.size());
                            }
                        }
                    }
                }
                appendStarts(sb, "nether_complexes_starts", netherComplexStarts, false);
                sb.append("    },\n");

                // The End
                RandomState endRs = RandomState.create(noises, seed, endSettings.value());
                ChunkGeneratorStructureState endState = ChunkGeneratorStructureState.createForNormal(
                    endRs, seed, ChunkPos.ZERO, endBiomes, setsReg
                );
                endState.ensureStructuresGenerated();

                sb.append("    \"end\": {\n");
                appendPlacements(sb, endState, END_PLACE_MIN_X, END_PLACE_MAX_X, -END_PLACE_RANGE_Z, END_PLACE_RANGE_Z);

                List<StartRecord> endCityStarts = new ArrayList<>();
                for (Holder<StructureSet> h : endState.possibleStructureSets()) {
                    String id = h.unwrapKey().map(k -> k.identifier().toString()).orElse("");
                    if (!id.equals("minecraft:end_cities")) continue;
                    StructurePlacement pl = h.value().placement();
                    for (int cx = END_PLACE_MIN_X; cx <= END_PLACE_MAX_X; cx++) {
                        for (int cz = -END_PLACE_RANGE_Z; cz <= END_PLACE_RANGE_Z; cz++) {
                            if (pl.isStructureChunk(endState, cx, cz)) {
                                StartRecord rec = generateForSet(
                                    h.value(), fullAccess, endGen, endBiomes, endRs,
                                    templates, seed, new ChunkPos(cx, cz), endHeight, Level.END
                                );
                                endCityStarts.add(rec);
                                System.out.println("end seed=" + seed + " (" + cx + "," + cz + ") -> "
                                    + rec.structure + " pieces=" + rec.pieceBoxes.size());
                            }
                        }
                    }
                }
                appendStarts(sb, "end_cities_starts", endCityStarts, false);
                sb.append("    }\n");

                sb.append("  }").append(si + 1 < SEEDS.length ? ",\n" : "\n");
            }
            sb.append("}\n");

            Files.writeString(Path.of(args[0]), sb.toString(), StandardCharsets.UTF_8);
            System.out.println("Wrote multidim structure golden to " + args[0]);
        }
        System.exit(0);
    }
}
