package rine.paper;

import org.w3c.dom.Document;
import org.w3c.dom.Element;
import org.w3c.dom.Node;
import org.w3c.dom.NodeList;
import rine.api.Log;

import javax.xml.parsers.DocumentBuilderFactory;
import java.io.File;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URI;
import java.net.URL;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Resolves Maven `group:artifact:version` coordinates declared in `plugin.yml` / `paper-plugin.yml`
 * `libraries:`, including 1-level transitive compile/runtime `<dependencies>` from each artifact's `.pom`.
 * Checks local `~/.m2/repository` and `<pluginsDir>/.libraries` first, falling back to Maven Central when online.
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
        Set<String> seen = new LinkedHashSet<>();

        for (String coord : coordinates) {
            if (coord == null || coord.isBlank()) continue;
            resolveSingle(coord.trim(), localM2, cacheRoot, offline, seen, urls, true);
        }
        return urls;
    }

    private static void resolveSingle(
        String coord,
        Path localM2,
        Path cacheRoot,
        boolean offline,
        Set<String> seen,
        List<URL> urls,
        boolean resolveTransitive
    ) {
        String[] parts = coord.split(":");
        if (parts.length < 3) {
            Log.warn("invalid library coordinate (expected group:artifact:version): " + coord);
            return;
        }
        String group = parts[0].trim();
        String artifact = parts[1].trim();
        String version = parts[2].trim();
        String canonical = group + ":" + artifact + ":" + version;
        if (!seen.add(canonical)) return;

        String baseRel = group.replace('.', '/') + "/" + artifact + "/" + version + "/" + artifact + "-" + version;
        String jarRel = baseRel + ".jar";
        String pomRel = baseRel + ".pom";

        Path jarPath = locateOrDownload(jarRel, localM2, cacheRoot, offline, coord, true);
        if (jarPath != null) {
            addUrl(urls, jarPath);
        }

        if (resolveTransitive) {
            Path pomPath = locateOrDownload(pomRel, localM2, cacheRoot, offline, coord + " (pom)", false);
            if (pomPath != null) {
                for (String depCoord : parsePomDependencies(pomPath, group, artifact, version)) {
                    resolveSingle(depCoord, localM2, cacheRoot, offline, seen, urls, false);
                }
            }
        }
    }

    private static Path locateOrDownload(String rel, Path localM2, Path cacheRoot, boolean offline, String label, boolean warnMissing) {
        Path m2 = localM2.resolve(rel);
        if (Files.isRegularFile(m2)) return m2;
        Path cached = cacheRoot.resolve(rel);
        if (Files.isRegularFile(cached)) return cached;
        if (offline) {
            if (warnMissing) Log.warn("offline mode: skipping download of library " + label);
            return null;
        }
        if (download(MAVEN_CENTRAL + rel, cached)) return cached;
        if (warnMissing) Log.warn("failed to resolve Maven library: " + label);
        return null;
    }

    private static List<String> parsePomDependencies(Path pomPath, String selfGroup, String selfArtifact, String selfVersion) {
        List<String> out = new ArrayList<>();
        try (InputStream in = Files.newInputStream(pomPath)) {
            DocumentBuilderFactory dbf = DocumentBuilderFactory.newInstance();
            dbf.setFeature("http://apache.org/xml/features/disallow-doctype-decl", true);
            Document doc = dbf.newDocumentBuilder().parse(in);
            Element root = doc.getDocumentElement();
            if (root == null) return out;

            Map<String, String> props = new HashMap<>();
            props.put("project.groupId", selfGroup);
            props.put("project.artifactId", selfArtifact);
            props.put("project.version", selfVersion);
            props.put("pom.groupId", selfGroup);
            props.put("pom.artifactId", selfArtifact);
            props.put("pom.version", selfVersion);

            Element propsEl = firstChild(root, "properties");
            if (propsEl != null) {
                NodeList nl = propsEl.getChildNodes();
                for (int i = 0; i < nl.getLength(); i++) {
                    if (nl.item(i) instanceof Element pe) {
                        props.put(pe.getTagName(), pe.getTextContent().trim());
                    }
                }
            }

            Element depsEl = firstChild(root, "dependencies");
            if (depsEl == null) return out;
            NodeList deps = depsEl.getChildNodes();
            for (int i = 0; i < deps.getLength(); i++) {
                if (!(deps.item(i) instanceof Element dep)) continue;
                if (!"dependency".equals(dep.getTagName())) continue;
                String opt = childText(dep, "optional");
                if ("true".equalsIgnoreCase(opt)) continue;
                String scope = childText(dep, "scope");
                if (scope != null && !scope.isEmpty()
                    && !"compile".equalsIgnoreCase(scope)
                    && !"runtime".equalsIgnoreCase(scope)) {
                    continue;
                }
                String g = substituteProps(childText(dep, "groupId"), props);
                String a = substituteProps(childText(dep, "artifactId"), props);
                String v = substituteProps(childText(dep, "version"), props);
                if (g == null || a == null || v == null || g.isEmpty() || a.isEmpty() || v.isEmpty()) continue;
                if (v.contains("${") || v.startsWith("[") || v.startsWith("(")) continue;
                out.add(g + ":" + a + ":" + v);
            }
        } catch (Throwable t) {
            Log.warn("failed to parse POM " + pomPath.getFileName() + ": " + t.getMessage());
        }
        return out;
    }

    private static Element firstChild(Element parent, String name) {
        NodeList nl = parent.getChildNodes();
        for (int i = 0; i < nl.getLength(); i++) {
            Node n = nl.item(i);
            if (n instanceof Element e && name.equals(e.getTagName())) return e;
        }
        return null;
    }

    private static String childText(Element parent, String name) {
        Element el = firstChild(parent, name);
        return el == null ? null : el.getTextContent().trim();
    }

    private static String substituteProps(String val, Map<String, String> props) {
        if (val == null || !val.contains("${")) return val;
        String cur = val;
        for (int pass = 0; pass < 3; pass++) {
            int start = cur.indexOf("${");
            if (start < 0) break;
            int end = cur.indexOf('}', start + 2);
            if (end < 0) break;
            String key = cur.substring(start + 2, end);
            String repl = props.get(key);
            if (repl == null) break;
            cur = cur.substring(0, start) + repl + cur.substring(end + 1);
        }
        return cur;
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
