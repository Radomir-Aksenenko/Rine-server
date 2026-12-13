package org.apache.logging.log4j.core;

import org.apache.logging.log4j.Level;
import org.apache.logging.log4j.Marker;
import org.apache.logging.log4j.message.FlowMessageFactory;
import org.apache.logging.log4j.message.Message;
import org.apache.logging.log4j.message.MessageFactory;
import org.apache.logging.log4j.message.SimpleMessage;
import org.apache.logging.log4j.spi.AbstractLogger;

import java.util.Iterator;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;

/**
 * Minimal Log4j 2.x core {@code Logger} supporting {@link #addFilter(Filter)} so plugins like
 * FlectonePulse ({@code ((org.apache.logging.log4j.core.Logger) LogManager.getRootLogger()).addFilter(...)})
 * work without {@code ClassCastException}.
 */
public class Logger extends AbstractLogger {
    private static final Message EMPTY_MESSAGE = new SimpleMessage("");
    private static final ThreadLocal<Boolean> IN_FILTER = ThreadLocal.withInitial(() -> Boolean.FALSE);
    private static final ThreadLocal<ReusableLogEvent> EVENT_TL = ThreadLocal.withInitial(ReusableLogEvent::new);

    private final List<Filter> filters = new CopyOnWriteArrayList<>();
    private volatile boolean additive = true;
    private volatile Level level;

    protected Logger(String name) {
        super(name);
    }

    protected Logger(String name, MessageFactory messageFactory) {
        super(name, messageFactory);
    }

    protected Logger(String name, MessageFactory messageFactory, FlowMessageFactory flowMessageFactory) {
        super(name, messageFactory, flowMessageFactory);
    }

    public void addFilter(Filter filter) {
        if (filter != null) {
            filters.add(filter);
        }
    }

    public void removeFilter(Filter filter) {
        if (filter != null) {
            filters.remove(filter);
        }
    }

    public Iterator<Filter> getFilters() {
        return filters.iterator();
    }

    public void clearFilters() {
        filters.clear();
    }

    public int filterCount() {
        return filters.size();
    }

    public boolean isAdditive() {
        return additive;
    }

    public void setAdditive(boolean additive) {
        this.additive = additive;
    }

    public void setLevel(Level level) {
        this.level = level;
    }

    protected final Level configuredLevel() {
        return level;
    }

    @Override
    public Level getLevel() {
        return level != null ? level : Level.INFO;
    }

    protected boolean isFilteredOut(Level level, Marker marker, Message msg, Throwable t) {
        if (filters.isEmpty()) {
            return false;
        }
        if (Boolean.TRUE.equals(IN_FILTER.get())) {
            return false;
        }
        IN_FILTER.set(Boolean.TRUE);
        ReusableLogEvent event = EVENT_TL.get();
        Message safeMsg = msg != null ? msg : EMPTY_MESSAGE;
        event.reset(getName(), level, marker, safeMsg, t);
        try {
            for (Filter f : filters) {
                try {
                    Filter.Result r = f.filter(event);
                    if (r == Filter.Result.NEUTRAL) {
                        r = f.filter(this, level, marker, safeMsg, t);
                    }
                    if (r == Filter.Result.DENY) {
                        return true;
                    }
                } catch (Throwable ignored) {
                    // Faulty plugin filter must not crash server logging
                }
            }
            return false;
        } finally {
            event.clear();
            IN_FILTER.set(Boolean.FALSE);
        }
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, Message message, Throwable t) {
        return level != null && level.isMoreSpecificThan(getLevel());
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, CharSequence message, Throwable t) {
        return isEnabled(level, marker, (Message) null, t);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, Object message, Throwable t) {
        return isEnabled(level, marker, (Message) null, t);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, String message, Throwable t) {
        return isEnabled(level, marker, (Message) null, t);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, String message) {
        return isEnabled(level, marker, (Message) null, null);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, String message, Object... params) {
        return isEnabled(level, marker, (Message) null, null);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, String message, Object p0) {
        return isEnabled(level, marker, (Message) null, null);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1) {
        return isEnabled(level, marker, (Message) null, null);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2) {
        return isEnabled(level, marker, (Message) null, null);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3) {
        return isEnabled(level, marker, (Message) null, null);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4) {
        return isEnabled(level, marker, (Message) null, null);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5) {
        return isEnabled(level, marker, (Message) null, null);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5, Object p6) {
        return isEnabled(level, marker, (Message) null, null);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5, Object p6, Object p7) {
        return isEnabled(level, marker, (Message) null, null);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5, Object p6, Object p7, Object p8) {
        return isEnabled(level, marker, (Message) null, null);
    }

    @Override
    public boolean isEnabled(Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5, Object p6, Object p7, Object p8, Object p9) {
        return isEnabled(level, marker, (Message) null, null);
    }

    @Override
    public void logMessage(String fqcn, Level level, Marker marker, Message message, Throwable t) {
        // Subclasses route messages to Rine's logger after checking isFilteredOut(...)
    }

    private static final class ReusableLogEvent implements LogEvent {
        private String loggerName;
        private Level level;
        private Marker marker;
        private Message message;
        private Throwable thrown;
        private long timeMillis;

        void reset(String loggerName, Level level, Marker marker, Message message, Throwable thrown) {
            this.loggerName = loggerName;
            this.level = level;
            this.marker = marker;
            this.message = message;
            this.thrown = thrown;
            this.timeMillis = System.currentTimeMillis();
        }

        void clear() {
            this.loggerName = null;
            this.level = null;
            this.marker = null;
            this.message = null;
            this.thrown = null;
        }

        @Override public Message getMessage() { return message; }
        @Override public String getLoggerName() { return loggerName; }
        @Override public Level getLevel() { return level; }
        @Override public Throwable getThrown() { return thrown; }
        @Override public Marker getMarker() { return marker; }
        @Override public long getTimeMillis() { return timeMillis; }
        @Override public String getThreadName() { return Thread.currentThread().getName(); }
        @Override public long getThreadId() { return Thread.currentThread().threadId(); }
        @Override public int getThreadPriority() { return Thread.currentThread().getPriority(); }
    }
}
