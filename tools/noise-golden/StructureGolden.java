import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import net.minecraft.SharedConstants;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.biome.MultiNoiseBiomeSource;
import net.minecraft.world.level.biome.MultiNoiseBiomeSourceParameterList;
import net.minecraft.world.level.biome.MultiNoiseBiomeSourceParameterLists;
import net.minecraft.world.level.chunk.ChunkGeneratorStructureState;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.structure.StructureSet;
import net.minecraft.world.level.levelgen.structure.placement.ConcentricRingsStructurePlacement;
import net.minecraft.world.level.levelgen.structure.placement.RandomSpreadStructurePlacement;
import net.minecraft.world.level.levelgen.structure.placement.StructurePlacement;

/**
 * Generates golden vanilla 26.3 structure placement outputs (all Overworld RandomSpread
 * structure sets + all 128 Stronghold ConcentricRings chunk positions) for Rust verification.
 *
 * Usage: java -cp <jars> StructureGolden <out-json>
 */
public class StructureGolden {
    static final long[] SEEDS = {1592598566L, 12345L};
    static final int RANGE = 64;

    public static void main(String[] args) throws Exception {
        if (args.length < 1) {
            System.err.println("Usage: StructureGolden <out-json>");
            System.exit(1);
        }
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();

        try (var packs = new MultiPackResourceManager(
                PackType.SERVER_DATA,
                List.of(ServerPacksSource.createVanillaPackSource().fullResources()))) {
            var layers = RegistryLayer.createRegistryAccess();
            var tags = TagLoader.loadTagsForExistingRegistries(packs, layers.getLayer(RegistryLayer.STATIC));
            var context = TagLoader.buildUpdatedLookups(layers.getAccessForLoading(RegistryLayer.WORLD), tags);
            var lookup = RegistryDataLoader.load(packs, context, RegistryDataLoader.WORLD_REGISTRIES, Runnable::run).join();
            tags.forEach(tag -> tag.apply());

            HolderLookup.RegistryLookup<NoiseGeneratorSettings> settingsReg = lookup.lookupOrThrow(Registries.NOISE_SETTINGS);
            Holder<NoiseGeneratorSettings> overworldSettings = settingsReg.getOrThrow(NoiseGeneratorSettings.OVERWORLD);
            HolderLookup.RegistryLookup<MultiNoiseBiomeSourceParameterList> paramReg =
                lookup.lookupOrThrow(Registries.MULTI_NOISE_BIOME_SOURCE_PARAMETER_LIST);
            Holder<MultiNoiseBiomeSourceParameterList> owParams = paramReg.getOrThrow(MultiNoiseBiomeSourceParameterLists.OVERWORLD);
            MultiNoiseBiomeSource biomeSource = MultiNoiseBiomeSource.createFromPreset(owParams);
            HolderLookup.RegistryLookup<StructureSet> setsReg = lookup.lookupOrThrow(Registries.STRUCTURE_SET);
            var noises = lookup.lookupOrThrow(Registries.NOISE);

            StringBuilder sb = new StringBuilder();
            sb.append("{\n");
            for (int si = 0; si < SEEDS.length; si++) {
                long seed = SEEDS[si];
                RandomState randomState = RandomState.create(noises, seed, overworldSettings.value());
                ChunkGeneratorStructureState state = ChunkGeneratorStructureState.createForNormal(
                    randomState, seed, ChunkPos.ZERO, biomeSource, setsReg
                );
                state.ensureStructuresGenerated();

                List<Holder<StructureSet>> sets = new ArrayList<>(state.possibleStructureSets());
                sets.sort(Comparator.comparing(h -> h.unwrapKey().map(k -> k.identifier().toString()).orElse("")));

                sb.append("  \"").append(seed).append("\": {\n");
                for (int i = 0; i < sets.size(); i++) {
                    Holder<StructureSet> h = sets.get(i);
                    String id = h.unwrapKey().map(k -> k.identifier().toString()).orElse("unknown");
                    StructurePlacement pl = h.value().placement();
                    sb.append("    \"").append(id).append("\": [");
                    if (pl instanceof ConcentricRingsStructurePlacement rings) {
                        List<ChunkPos> positions = state.getRingPositionsFor(rings);
                        if (positions != null) {
                            for (int j = 0; j < positions.size(); j++) {
                                if (j > 0) sb.append(",");
                                ChunkPos cp = positions.get(j);
                                sb.append("[").append(cp.x()).append(",").append(cp.z()).append("]");
                            }
                        }
                    } else if (pl instanceof RandomSpreadStructurePlacement) {
                        boolean first = true;
                        for (int cx = -RANGE; cx <= RANGE; cx++) {
                            for (int cz = -RANGE; cz <= RANGE; cz++) {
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
                sb.append("  }").append(si + 1 < SEEDS.length ? ",\n" : "\n");
            }
            sb.append("}\n");
            Files.writeString(Path.of(args[0]), sb.toString(), StandardCharsets.UTF_8);
            System.out.println("Wrote structure golden to " + args[0]);
        }
        System.exit(0);
    }
}
