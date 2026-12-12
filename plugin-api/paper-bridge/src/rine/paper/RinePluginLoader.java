package rine.paper;

import org.bukkit.plugin.PluginDescriptionFile;
import org.bukkit.plugin.PluginLoadOrder;
import org.yaml.snakeyaml.DumperOptions;
import org.yaml.snakeyaml.Yaml;
import rine.api.Log;

import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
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
 * deterministic topological load order honoring `depend`, `softdepend`, `loadbefore`, `provides`,
 * and `load: STARTUP` vs `POSTWORLD`.
 */
public final class RinePluginLoader {
    public enum Kind { PAPER, RINE }

    public record Candidate(
        Path jarPath,
        Kind kind,
        PluginDescriptionFile desc,
        String bootstrapper,
        String loaderClass,
        List<String> provides,
        boolean startupLoad,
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

            if (target == paperYml) {
                Map<String, Object> raw;
                try (InputStream is = jf.getInputStream(target)) {
                    Object parsed = new Yaml().load(is);
                    if (!(parsed instanceof Map<?, ?> m)) {
                        throw new IllegalArgumentException("paper-plugin.yml is not a YAML mapping");
                    }
                    raw = (Map<String, Object>) m;
                }
                return parsePaperDescriptor(jarPath, kind, raw);
            }

            PluginDescriptionFile desc;
            try (InputStream is = jf.getInputStream(target)) {
                desc = new PluginDescriptionFile(is);
            }
            List<String> libraries = new ArrayList<>();
            if (desc.getLibraries() != null) libraries.addAll(desc.getLibraries());
            List<String> provides = desc.getProvides() != null ? desc.getProvides() : List.of();
            boolean startup = desc.getLoad() == PluginLoadOrder.STARTUP;
            List<String> dep = desc.getDepend() != null ? desc.getDepend() : List.of();
            List<String> soft = desc.getSoftDepend() != null ? desc.getSoftDepend() : List.of();
            List<String> before = desc.getLoadBefore() != null ? desc.getLoadBefore() : List.of();

            return new Candidate(jarPath, kind, desc, null, null, provides, startup, dep, soft, before, libraries);
        }
    }

    @SuppressWarnings("unchecked")
    private static Candidate parsePaperDescriptor(Path jarPath, Kind kind, Map<String, Object> raw) throws Exception {
        String bootstrapper = str(raw.get("bootstrapper"));
        String loaderClass = str(raw.get("loader"));

        Set<String> depSet = new LinkedHashSet<>();
        Set<String> softSet = new LinkedHashSet<>();
        Set<String> beforeSet = new LinkedHashSet<>();

        Object depsObj = raw.get("dependencies");
        if (depsObj instanceof Map<?, ?> depsMap) {
            parsePaperDepsSection(depsMap.get("bootstrap"), depSet, softSet, beforeSet);
            parsePaperDepsSection(depsMap.get("server"), depSet, softSet, beforeSet);
        }
        // Also honor legacy keys if present alongside dependencies
        addAllStrings(raw.get("depend"), depSet);
        addAllStrings(raw.get("softdepend"), softSet);
        addAllStrings(raw.get("loadbefore"), beforeSet);

        Map<String, Object> compat = new LinkedHashMap<>();
        copyIfPresent(raw, compat, "name");
        copyIfPresent(raw, compat, "version");
        copyIfPresent(raw, compat, "main");
        copyIfPresent(raw, compat, "api-version");
        copyIfPresent(raw, compat, "description");
        copyIfPresent(raw, compat, "author");
        copyIfPresent(raw, compat, "authors");
        copyIfPresent(raw, compat, "contributors");
        copyIfPresent(raw, compat, "website");
        copyIfPresent(raw, compat, "prefix");
        copyIfPresent(raw, compat, "load");
        copyIfPresent(raw, compat, "provides");
        copyIfPresent(raw, compat, "default-permission");
        copyIfPresent(raw, compat, "permissions");
        copyIfPresent(raw, compat, "libraries");
        if (!depSet.isEmpty()) compat.put("depend", new ArrayList<>(depSet));
        if (!softSet.isEmpty()) compat.put("softdepend", new ArrayList<>(softSet));
        if (!beforeSet.isEmpty()) compat.put("loadbefore", new ArrayList<>(beforeSet));

        DumperOptions opts = new DumperOptions();
        opts.setDefaultFlowStyle(DumperOptions.FlowStyle.BLOCK);
        String yamlText = new Yaml(opts).dump(compat);
        PluginDescriptionFile desc;
        try (InputStream bais = new ByteArrayInputStream(yamlText.getBytes(StandardCharsets.UTF_8))) {
            desc = new PluginDescriptionFile(bais);
        }

        List<String> libraries = new ArrayList<>();
        if (desc.getLibraries() != null) libraries.addAll(desc.getLibraries());
        List<String> provides = desc.getProvides() != null ? desc.getProvides() : List.of();
        boolean startup = desc.getLoad() == PluginLoadOrder.STARTUP;

        return new Candidate(
            jarPath, kind, desc, bootstrapper, loaderClass, provides, startup,
            new ArrayList<>(depSet), new ArrayList<>(softSet), new ArrayList<>(beforeSet), libraries
        );
    }

    private static void parsePaperDepsSection(
        Object sectionObj,
        Set<String> depSet,
        Set<String> softSet,
        Set<String> beforeSet
    ) {
        if (!(sectionObj instanceof Map<?, ?> sec)) return;
        for (Map.Entry<?, ?> e : sec.entrySet()) {
            if (e.getKey() == null) continue;
            String depName = e.getKey().toString().trim();
            if (depName.isEmpty()) continue;
            String load = "BEFORE";
            boolean required = true;
            if (e.getValue() instanceof Map<?, ?> cfg) {
                Object l = cfg.get("load");
                if (l != null) load = l.toString().trim().toUpperCase();
                Object req = cfg.get("required");
                if (req instanceof Boolean b) required = b;
                else if (req != null) required = Boolean.parseBoolean(req.toString());
            }
            if ("AFTER".equals(load)) {
                beforeSet.add(depName);
            } else if ("OMIT".equals(load)) {
                if (required) depSet.add(depName);
            } else {
                if (required) depSet.add(depName);
                else softSet.add(depName);
            }
        }
    }

    private static void copyIfPresent(Map<String, Object> src, Map<String, Object> dst, String key) {
        if (src.containsKey(key) && src.get(key) != null) {
            dst.put(key, src.get(key));
        }
    }

    private static void addAllStrings(Object listObj, Set<String> out) {
        if (listObj instanceof Iterable<?> it) {
            for (Object o : it) {
                if (o != null && !o.toString().isBlank()) out.add(o.toString().trim());
            }
        }
    }

    private static String str(Object o) {
        if (o instanceof String s && !s.isBlank()) return s.trim();
        return null;
    }

    /** Kahn's algorithm honoring `provides:`, `load: STARTUP` priority, missing hard-dep filtering, and cycle fallback. */
    public static List<Candidate> topologicalSort(List<Candidate> candidates) {
        if (candidates.isEmpty()) return Collections.emptyList();

        Map<String, Candidate> byKey = new LinkedHashMap<>();
        Map<String, String> aliasToCanonical = new HashMap<>();
        for (Candidate c : candidates) {
            String key = c.name().toLowerCase();
            byKey.put(key, c);
            aliasToCanonical.put(key, key);
            for (String alias : c.provides()) {
                if (alias != null && !alias.isBlank()) {
                    aliasToCanonical.putIfAbsent(alias.toLowerCase(), key);
                }
            }
        }

        // Iteratively remove plugins with missing hard dependencies
        boolean changed = true;
        while (changed) {
            changed = false;
            var it = byKey.entrySet().iterator();
            while (it.hasNext()) {
                Candidate c = it.next().getValue();
                for (String d : c.depend()) {
                    String resolved = aliasToCanonical.get(d.toLowerCase());
                    if (resolved == null || !byKey.containsKey(resolved)) {
                        Log.error("skipping plugin " + c.name() + ": missing required dependency '" + d + "'", null);
                        it.remove();
                        changed = true;
                        break;
                    }
                }
            }
        }

        if (byKey.size() <= 1) return new ArrayList<>(byKey.values());

        Map<String, Set<String>> adj = new HashMap<>();
        Map<String, Integer> indeg = new HashMap<>();
        for (String k : byKey.keySet()) {
            adj.put(k, new LinkedHashSet<>());
            indeg.put(k, 0);
        }

        for (Candidate c : byKey.values()) {
            String self = c.name().toLowerCase();
            for (String d : c.depend()) {
                String dk = aliasToCanonical.get(d.toLowerCase());
                if (dk != null && !dk.equals(self) && byKey.containsKey(dk) && adj.get(dk).add(self)) {
                    indeg.put(self, indeg.get(self) + 1);
                }
            }
            for (String sd : c.softDepend()) {
                String sdk = aliasToCanonical.get(sd.toLowerCase());
                if (sdk != null && !sdk.equals(self) && byKey.containsKey(sdk) && adj.get(sdk).add(self)) {
                    indeg.put(self, indeg.get(self) + 1);
                }
            }
            for (String lb : c.loadBefore()) {
                String lbk = aliasToCanonical.get(lb.toLowerCase());
                if (lbk != null && !lbk.equals(self) && byKey.containsKey(lbk) && adj.get(self).add(lbk)) {
                    indeg.put(lbk, indeg.get(lbk) + 1);
                }
            }
        }

        Comparator<String> cmp = Comparator
            .comparing((String k) -> !byKey.get(k).startupLoad())
            .thenComparing(Comparator.naturalOrder());
        PriorityQueue<String> ready = new PriorityQueue<>(cmp);
        for (Map.Entry<String, Integer> e : indeg.entrySet()) {
            if (e.getValue() == 0) ready.add(e.getKey());
        }

        List<Candidate> ordered = new ArrayList<>(byKey.size());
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
            Log.warn("cyclic plugin dependencies detected; appending remaining plugins in load/alphabetical order");
            List<String> rem = new ArrayList<>();
            for (String k : byKey.keySet()) {
                if (!emitted.contains(k)) rem.add(k);
            }
            rem.sort(cmp);
            for (String k : rem) ordered.add(byKey.get(k));
        }
        return ordered;
    }
}
