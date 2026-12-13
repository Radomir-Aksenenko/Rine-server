package org.apache.logging.log4j.core;

import org.apache.logging.log4j.Level;
import org.apache.logging.log4j.Marker;
import org.apache.logging.log4j.message.Message;

/**
 * Minimal Log4j 2.x {@code LogEvent} interface passed to plugin {@link Filter} implementations.
 */
public interface LogEvent {
    Message getMessage();

    String getLoggerName();

    Level getLevel();

    Throwable getThrown();

    Marker getMarker();

    long getTimeMillis();

    default String getLoggerFqcn() {
        return "";
    }

    default long getNanoTime() {
        return 0L;
    }

    default String getThreadName() {
        return Thread.currentThread().getName();
    }

    default long getThreadId() {
        return Thread.currentThread().threadId();
    }

    default int getThreadPriority() {
        return Thread.currentThread().getPriority();
    }

    default StackTraceElement getSource() {
        return null;
    }

    default boolean isIncludeLocation() {
        return false;
    }

    default void setIncludeLocation(boolean locationRequired) {}

    default boolean isEndOfBatch() {
        return false;
    }

    default void setEndOfBatch(boolean endOfBatch) {}
}
