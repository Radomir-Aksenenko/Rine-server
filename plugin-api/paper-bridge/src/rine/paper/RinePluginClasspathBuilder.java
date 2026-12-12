package rine.paper;

import io.papermc.paper.plugin.bootstrap.PluginProviderContext;
import io.papermc.paper.plugin.loader.PluginClasspathBuilder;
import io.papermc.paper.plugin.loader.library.ClassPathLibrary;
import io.papermc.paper.plugin.loader.library.LibraryStore;
import net.kyori.adventure.text.logger.slf4j.ComponentLogger;
import org.bukkit.plugin.PluginDescriptionFile;
import rine.api.Log;

import java.io.File;
import java.net.URL;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/**
 * Paper 26.3 `PluginClasspathBuilder` implementation invoked on `io.papermc.paper.plugin.loader.PluginLoader`
 * before creating the plugin's main `RinePluginClassLoader`.
 */
public final class RinePluginClasspathBuilder implements PluginClasspathBuilder {
    private final PluginProviderContext context;
    private final List<URL> urls = new ArrayList<>();
    private final LibraryStore store = path -> {
        if (path != null) {
            try {
                urls.add(path.toUri().toURL());
            } catch (Exception e) {
                Log.warn("failed to add library path " + path + ": " + e.getMessage());
            }
        }
    };

    public RinePluginClasspathBuilder(PluginDescriptionFile desc, File dataFolder, File jarFile) {
        this.context = Proxies.implement(PluginProviderContext.class, new Object() {
            public io.papermc.paper.plugin.configuration.PluginMeta getConfiguration() { return desc; }
            public Path getDataDirectory() { return dataFolder.toPath(); }
            public ComponentLogger getLogger() { return ComponentLogger.logger(desc.getName()); }
            public Path getPluginSource() { return jarFile.toPath(); }
        });
    }

    @Override
    public PluginClasspathBuilder addLibrary(ClassPathLibrary library) {
        if (library == null) return this;
        try {
            library.register(store);
        } catch (NoClassDefFoundError e) {
            Log.warn("skipping ClassPathLibrary " + library.getClass().getName() + " (missing runtime dependency: " + e.getMessage() + ")");
        } catch (Throwable t) {
            Log.error("ClassPathLibrary.register failed for " + library.getClass().getName(), t);
        }
        return this;
    }

    @Override
    public PluginProviderContext getContext() {
        return context;
    }

    public List<URL> resolvedUrls() {
        return Collections.unmodifiableList(urls);
    }
}
