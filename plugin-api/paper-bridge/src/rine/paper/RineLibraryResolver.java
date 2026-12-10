package rine.paper;

import rine.api.Log;

import java.io.File;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URI;
import java.net.URL;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.util.ArrayList;
import java.util.List;

/**
 * Resolves Maven `group:artifact:version` coordinates declared in `plugin.yml` `libraries:`.
 * Checks local `~/.m2/repository` and `<pluginsDir>/.libraries` first, falling back to
 * Maven Central download when online.
 */
public final class RineLibraryResolver {
    private static final String MAVEN_CENTRAL = "https://repo1.maven.org/maven2/";

    private RineLibraryResolver() {}

    public static List<URL> resolve(List<String> coordinates, File pluginsDir) {
        List<URL> urls = new ArrayList<>();
        if (coordinates == null || coordinates.isEmpty()) return urls;
        Path localM2 = Path.of(System.getProperty("user.home", "."), ".m2", "repository");
        Path cacheRoot = (pluginsDir != null ? pluginsDir.toPath() : Path.of("plugins")).resolve(".libraries");
        boolean offline = "1".equals(System.getenv("RINE_OFFLINE")) || Boolean.getBoolean("rine.offline");

        for (String coord : coordinates) {
            if (coord == null || coord.isBlank()) continue;
            String[] parts = coord.trim().split(":");
            if (parts.length < 3) {
                Log.warn("invalid library coordinate (expected group:artifact:version): " + coord);
                continue;
            }
            String groupPath = parts[0].replace('.', '/');
            String artifact = parts[1];
            String version = parts[2];
            String rel = groupPath + "/" + artifact + "/" + version + "/" + artifact + "-" + version + ".jar";

            Path m2Jar = localM2.resolve(rel);
            if (Files.isRegularFile(m2Jar)) {
                addUrl(urls, m2Jar);
                continue;
            }
            Path cachedJar = cacheRoot.resolve(rel);
            if (Files.isRegularFile(cachedJar)) {
                addUrl(urls, cachedJar);
                continue;
            }
            if (offline) {
                Log.warn("offline mode: skipping download of library " + coord);
                continue;
            }
            if (download(MAVEN_CENTRAL + rel, cachedJar)) {
                addUrl(urls, cachedJar);
            } else {
                Log.warn("failed to resolve Maven library: " + coord);
            }
        }
        return urls;
    }

    private static void addUrl(List<URL> urls, Path p) {
        try {
            urls.add(p.toUri().toURL());
        } catch (Exception e) {
            Log.error("bad library URL for " + p, e);
        }
    }

    private static boolean download(String urlStr, Path dest) {
        try {
            Files.createDirectories(dest.getParent());
            HttpURLConnection conn = (HttpURLConnection) URI.create(urlStr).toURL().openConnection();
            conn.setConnectTimeout(4000);
            conn.setReadTimeout(8000);
            conn.setRequestProperty("User-Agent", "Rine-PluginLoader/26.3");
            if (conn.getResponseCode() != 200) {
                return false;
            }
            Path tmp = dest.resolveSibling(dest.getFileName().toString() + ".part");
            try (InputStream in = conn.getInputStream()) {
                Files.copy(in, tmp, StandardCopyOption.REPLACE_EXISTING);
            }
            Files.move(tmp, dest, StandardCopyOption.REPLACE_EXISTING);
            Log.info("downloaded library " + dest.getFileName());
            return true;
        } catch (Throwable t) {
            return false;
        }
    }
}
