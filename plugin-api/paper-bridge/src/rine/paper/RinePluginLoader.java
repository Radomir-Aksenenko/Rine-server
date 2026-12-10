package rine.paper;

import org.bukkit.plugin.PluginDescriptionFile;
import org.yaml.snakeyaml.Yaml;
import rine.api.Log;

import java.io.File;
import java.io.InputStream;
import java.nio.file.Path;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.PriorityQueue;
import java.util.Set;
import java.util.jar.JarEntry;
import java.util.jar.JarFile;

/**
 * Discovers plugin descriptors (`plugin.yml`, `paper-plugin.yml`, `rine.yml`) and computes
 * deterministic topological load order honoring `depend`, `softdepend`, and `loadbefore`.
 */
public final class RinePluginLoader {
    public enum Kind { PAPER, RINE }

    public record Candidate(
        Path jarPath,
        Kind kind,
        PluginDescriptionFile desc,
        String bootstrapper,
        List<String> depend,
        List<String> softDepend,
        List<String> loadBefore,
        List<String> libraries
    ) {
        public String name() { return desc.getName(); }
    }

    private RinePluginLoader() {}

    public static List<Candidate> discoverAndSort(String[] jarPaths) {
        List<Candidate> scanned = new ArrayList<>();
        for (String jp : jarPaths) {
            try {
                Candidate c = inspect(Path.of(jp));
                if (c != null) scanned.add(c);
            } catch (Throwable t) {
                Log.error("failed to inspect plugin jar " + jp, t);
            }
        }
        return topologicalSort(scanned);
    }

    @SuppressWarnings("unchecked")
    private static Candidate inspect(Path jarPath) throws Exception {
        File jarFile = jarPath.toFile();
        try (JarFile jf = new JarFile(jarFile)) {
            JarEntry paperYml = jf.getJarEntry("paper-plugin.yml");
            JarEntry pluginYml = jf.getJarEntry("plugin.yml");
            JarEntry rineYml = jf.getJarEntry("rine.yml");

            JarEntry target = paperYml != null ? paperYml : (pluginYml != null ? pluginYml : rineYml);
            if (target == null) {
                Log.warn("no plugin.yml, paper-plugin.yml, or rine.yml in " + jarPath + ", skipped");
                return null;
            }
            Kind kind = (target == rineYml) ? Kind.RINE : Kind.PAPER;

            PluginDescriptionFile desc;
            try (InputStream is = jf.getInputStream(target)) {
                desc = new PluginDescriptionFile(is);
            }

            String bootstrapper = null;
            List<String> libraries = new ArrayList<>();
            if (desc.getLibraries() != null) libraries.addAll(desc.getLibraries());

            if (target == paperYml) {
                try (InputStream is = jf.getInputStream(target)) {
                    Object parsed = new Yaml().load(is);
                    if (parsed instanceof Map<?, ?> map) {
                        Object bs = map.get("bootstrapper");
                        if (bs instanceof String s && !s.isBlank()) {
                            bootstrapper = s.trim();
                        }
                    }
                } catch (Throwable ignored) {}
            }

            List<String> dep = desc.getDepend() != null ? desc.getDepend() : List.of();
            List<String> soft = desc.getSoftDepend() != null ? desc.getSoftDepend() : List.of();
            List<String> before = desc.getLoadBefore() != null ? desc.getLoadBefore() : List.of();

            return new Candidate(jarPath, kind, desc, bootstrapper, dep, soft, before, libraries);
        }
    }

    /** Kahn's algorithm with deterministic alphabetical tie-breaking and cycle fallback. */
    public static List<Candidate> topologicalSort(List<Candidate> candidates) {
        if (candidates.size() <= 1) return new ArrayList<>(candidates);

        Map<String, Candidate> byKey = new LinkedHashMap<>();
        for (Candidate c : candidates) {
            byKey.put(c.name().toLowerCase(), c);
        }

        Map<String, Set<String>> adj = new HashMap<>();
        Map<String, Integer> indeg = new HashMap<>();
        for (String k : byKey.keySet()) {
            adj.put(k, new LinkedHashSet<>());
            indeg.put(k, 0);
        }

        for (Candidate c : candidates) {
            String self = c.name().toLowerCase();
            for (String d : c.depend()) {
                String dk = d.toLowerCase();
                if (!byKey.containsKey(dk)) {
                    Log.warn("plugin " + c.name() + " depends on missing plugin: " + d);
                    continue;
                }
                if (adj.get(dk).add(self)) {
                    indeg.put(self, indeg.get(self) + 1);
                }
            }
            for (String sd : c.softDepend()) {
                String sdk = sd.toLowerCase();
                if (byKey.containsKey(sdk) && adj.get(sdk).add(self)) {
                    indeg.put(self, indeg.get(self) + 1);
                }
            }
            for (String lb : c.loadBefore()) {
                String lbk = lb.toLowerCase();
                if (byKey.containsKey(lbk) && adj.get(self).add(lbk)) {
                    indeg.put(lbk, indeg.get(lbk) + 1);
                }
            }
        }

        PriorityQueue<String> ready = new PriorityQueue<>();
        for (Map.Entry<String, Integer> e : indeg.entrySet()) {
            if (e.getValue() == 0) ready.add(e.getKey());
        }

        List<Candidate> ordered = new ArrayList<>(candidates.size());
        Set<String> emitted = new LinkedHashSet<>();
        while (!ready.isEmpty()) {
            String u = ready.poll();
            if (!emitted.add(u)) continue;
            ordered.add(byKey.get(u));
            for (String v : adj.getOrDefault(u, Collections.emptySet())) {
                int next = indeg.get(v) - 1;
                indeg.put(v, next);
                if (next == 0) ready.add(v);
            }
        }

        if (ordered.size() < byKey.size()) {
            Log.warn("cyclic plugin dependencies detected; appending remaining plugins alphabetically");
            List<String> rem = new ArrayList<>();
            for (String k : byKey.keySet()) {
                if (!emitted.contains(k)) rem.add(k);
            }
            rem.sort(Comparator.naturalOrder());
            for (String k : rem) ordered.add(byKey.get(k));
        }
        return ordered;
    }
}
