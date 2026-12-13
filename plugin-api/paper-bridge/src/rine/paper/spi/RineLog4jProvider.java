package rine.paper.spi;

import org.apache.logging.log4j.Level;
import org.apache.logging.log4j.Marker;
import org.apache.logging.log4j.core.Logger;
import org.apache.logging.log4j.message.Message;
import org.apache.logging.log4j.message.MessageFactory;
import org.apache.logging.log4j.spi.ExtendedLogger;
import org.apache.logging.log4j.spi.LoggerContext;
import org.apache.logging.log4j.spi.LoggerContextFactory;
import org.apache.logging.log4j.spi.Provider;
import rine.api.Log;
import rine.paper.Proxies;

import java.net.URI;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Log4j 2.26 `Provider` SPI bridging `LogManager.getLogger(...)` and `Plugin.getLog4JLogger()`
 * cleanly to `rine.api.Log` with zero missing-binding warnings on startup.
 */
public final class RineLog4jProvider extends Provider {
    public RineLog4jProvider() {
        super(10, "2.6.0", RineLoggerContextFactory.class);
    }

    public static void clearFiltersAll() {
        for (ExtendedLogger logger : RineLoggerContextFactory.CONTEXT.loggers.values()) {
            if (logger instanceof Logger coreLogger) {
                coreLogger.clearFilters();
            }
        }
    }

    public static final class RineLoggerContextFactory implements LoggerContextFactory {
        private static final RineLoggerContext CONTEXT = new RineLoggerContext();

        @Override
        public LoggerContext getContext(String fqcn, ClassLoader loader, Object externalContext, boolean currentContext) {
            return CONTEXT;
        }

        @Override
        public LoggerContext getContext(String fqcn, ClassLoader loader, Object externalContext, boolean currentContext, URI configLocation, String name) {
            return CONTEXT;
        }

        @Override
        public void removeContext(LoggerContext context) {}

        @Override
        public boolean isClassLoaderDependent() {
            return false;
        }
    }

    private static final class RineLoggerContext implements LoggerContext {
        private final Map<String, ExtendedLogger> loggers = new ConcurrentHashMap<>();

        @Override public Object getExternalContext() { return null; }

        @Override
        public ExtendedLogger getLogger(String name) {
            return getLogger(name, null);
        }

        @Override
        public ExtendedLogger getLogger(String name, MessageFactory messageFactory) {
            String key = (name == null || name.isEmpty()) ? "Rine" : name;
            return loggers.computeIfAbsent(key, k -> new RineLog4jLogger(k, messageFactory));
        }

        @Override public boolean hasLogger(String name) {
            String key = (name == null || name.isEmpty()) ? "Rine" : name;
            return loggers.containsKey(key);
        }
        @Override public boolean hasLogger(String name, MessageFactory messageFactory) { return hasLogger(name); }
        @Override public boolean hasLogger(String name, Class<? extends MessageFactory> messageFactoryClass) { return hasLogger(name); }
    }

    private static final class RineLog4jLogger extends Logger {
        RineLog4jLogger(String name, MessageFactory mf) {
            super(name, mf);
        }

        @Override
        public Level getLevel() {
            Level explicit = configuredLevel();
            return explicit != null ? explicit : (Proxies.isDebug() ? Level.DEBUG : Level.INFO);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, Message message, Throwable t) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, CharSequence message, Throwable t) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, Object message, Throwable t) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, String message, Throwable t) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, String message) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, String message, Object... params) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, String message, Object p0) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5, Object p6) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5, Object p6, Object p7) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5, Object p6, Object p7, Object p8) {
            return isLevelEnabled(level);
        }

        @Override
        public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5, Object p6, Object p7, Object p8, Object p9) {
            return isLevelEnabled(level);
        }

        private boolean isLevelEnabled(Level level) {
            if (level == null || level == Level.OFF) return false;
            Level configured = configuredLevel();
            Level threshold = configured != null ? configured : getLevel();
            return level.isMoreSpecificThan(threshold);
        }

        @Override
        public void logMessage(String fqcn, Level level, Marker marker, Message message, Throwable t) {
            if (isFilteredOut(level, marker, message, t)) {
                return;
            }
            String msg = "[" + getName() + "] " + (message != null ? message.getFormattedMessage() : "");
            if (level == Level.FATAL || level == Level.ERROR) {
                Log.error(msg, t);
            } else if (level == Level.WARN) {
                Log.warn(t != null ? msg + ": " + t : msg);
            } else if (level == Level.INFO) {
                Log.info(msg);
            } else if (isLevelEnabled(level)) {
                Log.info("[" + level.name() + "] " + msg);
            }
        }
    }
}
