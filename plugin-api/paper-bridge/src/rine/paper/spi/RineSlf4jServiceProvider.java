package rine.paper.spi;

import org.slf4j.ILoggerFactory;
import org.slf4j.IMarkerFactory;
import org.slf4j.Logger;
import org.slf4j.Marker;
import org.slf4j.event.Level;
import org.slf4j.helpers.BasicMarkerFactory;
import org.slf4j.helpers.FormattingTuple;
import org.slf4j.helpers.LegacyAbstractLogger;
import org.slf4j.helpers.MessageFormatter;
import org.slf4j.helpers.NOPMDCAdapter;
import org.slf4j.spi.MDCAdapter;
import org.slf4j.spi.SLF4JServiceProvider;
import rine.api.Log;
import rine.paper.Proxies;

import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/**
 * SLF4J 2.0 `SLF4JServiceProvider` bridging plugin SLF4J / `ComponentLogger` calls to `rine.api.Log`.
 */
public final class RineSlf4jServiceProvider implements SLF4JServiceProvider {
    private static final String REQUESTED_API_VERSION = "2.0.17";

    private ILoggerFactory loggerFactory;
    private IMarkerFactory markerFactory;
    private MDCAdapter mdcAdapter;

    @Override
    public void initialize() {
        this.loggerFactory = new RineLoggerFactory();
        this.markerFactory = new BasicMarkerFactory();
        this.mdcAdapter = new NOPMDCAdapter();
    }

    @Override public ILoggerFactory getLoggerFactory() { return loggerFactory; }
    @Override public IMarkerFactory getMarkerFactory() { return markerFactory; }
    @Override public MDCAdapter getMDCAdapter() { return mdcAdapter; }
    @Override public String getRequestedApiVersion() { return REQUESTED_API_VERSION; }

    private static final class RineLoggerFactory implements ILoggerFactory {
        private final Map<String, Logger> loggers = new ConcurrentHashMap<>();

        @Override
        public Logger getLogger(String name) {
            String key = (name == null || name.isEmpty()) ? "Rine" : name;
            return loggers.computeIfAbsent(key, RineSlf4jLogger::new);
        }
    }

    private static final class RineSlf4jLogger extends LegacyAbstractLogger {
        RineSlf4jLogger(String name) {
            this.name = name;
        }

        @Override public boolean isTraceEnabled() { return Proxies.isDebug(); }
        @Override public boolean isDebugEnabled() { return Proxies.isDebug(); }
        @Override public boolean isInfoEnabled() { return true; }
        @Override public boolean isWarnEnabled() { return true; }
        @Override public boolean isErrorEnabled() { return true; }

        @Override
        protected String getFullyQualifiedCallerName() {
            return null;
        }

        @Override
        protected void handleNormalizedLoggingCall(Level level, Marker marker, String msg, Object[] arguments, Throwable throwable) {
            FormattingTuple ft = MessageFormatter.arrayFormat(msg, arguments, throwable);
            String formatted = "[" + name + "] " + ft.getMessage();
            Throwable t = ft.getThrowable() != null ? ft.getThrowable() : throwable;
            switch (level) {
                case ERROR -> Log.error(formatted, t);
                case WARN -> Log.warn(t != null ? formatted + ": " + t : formatted);
                case INFO -> Log.info(formatted);
                case DEBUG, TRACE -> {
                    if (Proxies.isDebug()) Log.info("[" + level.name() + "] " + formatted);
                }
            }
        }
    }
}
