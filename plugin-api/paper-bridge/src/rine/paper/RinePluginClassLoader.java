package rine.paper;

import io.papermc.paper.plugin.configuration.PluginMeta;
import io.papermc.paper.plugin.provider.classloader.ConfiguredPluginClassLoader;
import io.papermc.paper.plugin.provider.classloader.PluginClassLoaderGroup;
import org.bukkit.plugin.PluginDescriptionFile;
import org.bukkit.plugin.java.JavaPlugin;
import rine.paper.spi.RineClassLoaderStorage;

import java.io.File;
import java.lang.reflect.Method;
import java.net.MalformedURLException;
import java.net.URL;
import java.net.URLClassLoader;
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
        synchronized (getClassLoadingLock(name)) {
            Class<?> c = findLoadedClass(name);
            if (c == null) {
                c = super.findClass(name);
            }
            if (resolve) {
                resolveClass(c);
            }
            return c;
        }
    }

    @Override
    public Class<?> loadClass(String name, boolean resolve, boolean checkGlobal, boolean checkLibraries) throws ClassNotFoundException {
        Class<?> c = findLoadedClass(name);
        if (c == null) {
            ClassLoader parent = getParent();
            if (parent != null) {
                try {
                    c = parent.loadClass(name);
                } catch (ClassNotFoundException ignored) {
                }
            }
        }
        if (c == null) {
            try {
                c = findClassLocal(name, false);
            } catch (ClassNotFoundException ignored) {
            }
        }
        if (c == null && checkGlobal) {
            Set<String> active = RESOLVING_GLOBAL.get();
            if (active.add(name)) {
                try {
                    c = RineClassLoaderStorage.findAcrossPlugins(name, this);
                } finally {
                    active.remove(name);
                }
            }
        }
        if (c == null) {
            throw new ClassNotFoundException(name);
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
