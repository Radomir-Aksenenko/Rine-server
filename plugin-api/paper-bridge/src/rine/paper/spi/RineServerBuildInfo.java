package rine.paper.spi;

import io.papermc.paper.ServerBuildInfo;
import net.kyori.adventure.key.Key;

import java.time.Instant;
import java.util.Optional;
import java.util.OptionalInt;

/** ServiceLoader SPI for `io.papermc.paper.ServerBuildInfo`. */
public final class RineServerBuildInfo implements ServerBuildInfo {
    @Override public Key brandId() { return Key.key("rine", "rine"); }
    @Override public boolean isBrandCompatible(Key brandId) { return true; }
    @Override public String brandName() { return "Rine"; }
    @Override public String minecraftVersionId() { return "26.3"; }
    @Override public String minecraftVersionName() { return "26.3"; }
    @Override public OptionalInt buildNumber() { return OptionalInt.of(1); }
    @Override public Instant buildTime() { return Instant.EPOCH; }
    @Override public Optional<String> gitBranch() { return Optional.of("master"); }
    @Override public Optional<String> gitCommit() { return Optional.of("rine"); }
    @Override public String asString(StringRepresentation representation) { return "Rine-26.3"; }
}
