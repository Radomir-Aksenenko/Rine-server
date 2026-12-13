package net.minecraft.world.level.biome;

import com.google.gson.JsonObject;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.QuartPos;
import rine.paper.NativeBridge;
import rine.paper.RineJson;

import java.util.Set;
import java.util.function.Predicate;

/** Vanilla 26.3 `net.minecraft.world.level.biome.BiomeSource` backed by Rine's NativeBridge. */
public abstract class BiomeSource {
    protected final String dimKey;

    protected BiomeSource() {
        this("minecraft:overworld");
    }

    protected BiomeSource(String dimKey) {
        this.dimKey = dimKey == null ? "minecraft:overworld" : dimKey;
    }

    public abstract Set<Holder<Biome>> possibleBiomes();

    public Holder<Biome> getNoiseBiome(int quartX, int quartY, int quartZ, Climate.Sampler sampler) {
        JsonObject res = RineJson.parseObject(NativeBridge.querySync(RineJson.query(
            "biome_at",
            "dim", dimKey,
            "x", QuartPos.toBlock(quartX),
            "y", QuartPos.toBlock(quartY),
            "z", QuartPos.toBlock(quartZ)
        )));
        if (res.has("name")) {
            return Biome.of(res.get("name").getAsString());
        }
        return Biome.PLAINS;
    }

    public BiomeResolver createResolver(Climate.Sampler sampler) {
        return (qx, qy, qz) -> getNoiseBiome(qx, qy, qz, sampler);
    }

    public BlockPos findBiomeHorizontal(int x, int y, int z, int radius, Predicate<Holder<Biome>> allowed) {
        int qy = QuartPos.fromBlock(y);
        int qRadius = QuartPos.fromBlock(radius);
        int qcx = QuartPos.fromBlock(x);
        int qcz = QuartPos.fromBlock(z);
        for (int r = 0; r <= qRadius; r++) {
            for (int dz = -r; dz <= r; dz++) {
                for (int dx = -r; dx <= r; dx++) {
                    if (Math.abs(dx) != r && Math.abs(dz) != r) continue;
                    Holder<Biome> b = getNoiseBiome(qcx + dx, qy, qcz + dz, Climate.empty());
                    if (allowed.test(b)) {
                        return new BlockPos(QuartPos.toBlock(qcx + dx), y, QuartPos.toBlock(qcz + dz));
                    }
                }
            }
        }
        return null;
    }
}
