package rine.paper;

import io.papermc.paper.plugin.configuration.PluginMeta;
import io.papermc.paper.plugin.provider.classloader.ConfiguredPluginClassLoader;
import io.papermc.paper.plugin.provider.classloader.PluginClassLoaderGroup;
import org.bukkit.plugin.PluginDescriptionFile;
import org.bukkit.plugin.java.JavaPlugin;
import rine.paper.remap.LegacyMappings;
import rine.paper.remap.LegacyPluginRemapper;
import rine.paper.spi.RineClassLoaderStorage;

import java.io.File;
import java.io.InputStream;
import java.lang.reflect.Method;
import java.net.JarURLConnection;
import java.net.MalformedURLException;
import java.net.URL;
import java.net.URLClassLoader;
import java.security.CodeSigner;
import java.security.CodeSource;
import java.util.HashSet;
import java.util.Set;

/**
 * Paper 26.3 `ConfiguredPluginClassLoader` for loading real `JavaPlugin` JARs
 * with cross-plugin class resolution via `RineClassLoaderStorage`.
 */
public final class RinePluginClassLoader extends URLClassLoader implements ConfiguredPluginClassLoader {
    private static final ThreadLocal<Set<String>> RESOLVING_GLOBAL = ThreadLocal.withInitial(HashSet::new);

    private final PluginDescriptionFile description;
    private final File dataFolder;
    private final File file;
    private final RineServer server;
    private final PluginClassLoaderGroup group;
    private JavaPlugin plugin;

    public RinePluginClassLoader(
        ClassLoader parent,
        PluginDescriptionFile description,
        File dataFolder,
        File file,
        RineServer server
    ) throws MalformedURLException {
        this(parent, description, dataFolder, file, server, java.util.List.of());
    }

    public RinePluginClassLoader(
        ClassLoader parent,
        PluginDescriptionFile description,
        File dataFolder,
        File file,
        RineServer server,
        java.util.List<URL> libraryUrls
    ) throws MalformedURLException {
        super(combineUrls(file, libraryUrls), parent);
        this.description = description;
        this.dataFolder = dataFolder;
        this.file = file;
        this.server = server;
        this.group = RineClassLoaderStorage.registerLoader(this);
    }

    private static URL[] combineUrls(File jarFile, java.util.List<URL> libs) throws MalformedURLException {
        int n = libs == null ? 0 : libs.size();
        URL[] urls = new URL[1 + n];
        urls[0] = jarFile.toURI().toURL();
        for (int i = 0; i < n; i++) urls[1 + i] = libs.get(i);
        return urls;
    }

    @Override
    public PluginMeta getConfiguration() {
        return description;
    }

    public Class<?> findClassLocal(String name) throws ClassNotFoundException {
        return findClassLocal(name, false);
    }

    public Class<?> findClassLocal(String name, boolean resolve) throws ClassNotFoundException {
        String mappedName = LegacyMappings.mapDotName(name);
        synchronized (getClassLoadingLock(mappedName)) {
            Class<?> c = findLoadedClass(mappedName);
            if (c == null) {
                String resPath = mappedName.replace('.', '/') + ".class";
                URL resUrl = findResource(resPath);
                if (resUrl == null) {
                    throw new ClassNotFoundException(mappedName);
                }
                byte[] raw;
                try (InputStream is = resUrl.openStream()) {
                    raw = is.readAllBytes();
                } catch (Throwable t) {
                    throw new ClassNotFoundException(mappedName, t);
                }
                byte[] remapped = LegacyPluginRemapper.remapClassBytes(raw);
                int dot = mappedName.lastIndexOf('.');
                if (dot > 0) {
                    String pkg = mappedName.substring(0, dot);
                    if (getDefinedPackage(pkg) == null) {
                        try {
                            definePackage(pkg, null, null, null, null, null, null, null);
                        } catch (IllegalArgumentException ignored) {
                        }
                    }
                }
                URL codeUrl = resolveCodeSourceUrl(resUrl);
                c = defineClass(mappedName, remapped, 0, remapped.length, new CodeSource(codeUrl, (CodeSigner[]) null));
            }
            if (resolve) {
                resolveClass(c);
            }
            return c;
        }
    }

    private URL resolveCodeSourceUrl(URL resUrl) {
        try {
            if ("jar".equals(resUrl.getProtocol()) && resUrl.openConnection() instanceof JarURLConnection jc) {
                return jc.getJarFileURL();
            }
            return file != null ? file.toURI().toURL() : resUrl;
        } catch (Throwable ignored) {
            return resUrl;
        }
    }

    @Override
    public Class<?> loadClass(String name, boolean resolve, boolean checkGlobal, boolean checkLibraries) throws ClassNotFoundException {
        String mappedName = LegacyMappings.mapDotName(name);
        Class<?> c = findLoadedClass(mappedName);
        if (c == null) {
            ClassLoader parent = getParent();
            if (parent != null) {
                try {
                    c = parent.loadClass(mappedName);
                } catch (ClassNotFoundException ignored) {
                }
            }
        }
        if (c == null) {
            try {
                c = findClassLocal(mappedName, false);
            } catch (ClassNotFoundException ignored) {
            }
        }
        if (c == null && checkGlobal) {
            Set<String> active = RESOLVING_GLOBAL.get();
            if (active.add(mappedName)) {
                try {
                    c = RineClassLoaderStorage.findAcrossPlugins(mappedName, this);
                } finally {
                    active.remove(mappedName);
                }
            }
        }
        if (c == null) {
            throw new ClassNotFoundException(mappedName);
        }
        if (resolve) {
            resolveClass(c);
        }
        return c;
    }

    @Override
    protected Class<?> findClass(String name) throws ClassNotFoundException {
        try {
            return findClassLocal(name, false);
        } catch (ClassNotFoundException e) {
            Set<String> active = RESOLVING_GLOBAL.get();
            if (active.add(name)) {
                try {
                    Class<?> other = RineClassLoaderStorage.findAcrossPlugins(name, this);
                    if (other != null) return other;
                } finally {
                    active.remove(name);
                }
            }
            throw e;
        }
    }

    @Override
    public void init(JavaPlugin plugin) {
        this.plugin = plugin;
        try {
            Method initMethod = null;
            for (Method m : JavaPlugin.class.getDeclaredMethods()) {
                if (m.getName().equals("init") && m.getParameterCount() == 6) {
                    initMethod = m;
                    break;
                }
            }
            if (initMethod != null) {
                initMethod.setAccessible(true);
                Class<?>[] pt = initMethod.getParameterTypes();
                // Paper 26.3 JavaPlugin.init(Server, PluginMeta, File dataFolder, File file, ClassLoader, PluginDescriptionFile)
                // or (PluginLoader, Server, PluginDescriptionFile, File, File, ClassLoader)
                if (pt[0] == org.bukkit.Server.class) {
                    initMethod.invoke(plugin, server.asBukkit(), description, dataFolder, file, this, description);
                } else {
                    initMethod.invoke(plugin, null, server.asBukkit(), description, dataFolder, file, this);
                }
            }
        } catch (Throwable t) {
            throw new RuntimeException("Failed to initialize JavaPlugin " + description.getName(), t);
        }
    }

    @Override
    public JavaPlugin getPlugin() {
        return plugin;
    }

    @Override
    public PluginClassLoaderGroup getGroup() {
        return group;
    }
}
