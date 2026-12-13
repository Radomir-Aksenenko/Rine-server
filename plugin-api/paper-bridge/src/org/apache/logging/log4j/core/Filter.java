package org.apache.logging.log4j.core;

import org.apache.logging.log4j.Level;
import org.apache.logging.log4j.Marker;
import org.apache.logging.log4j.message.Message;

/**
 * Minimal Log4j 2.x {@code Filter} SPI covering all 14 standard {@code filter(...)} overloads.
 */
public interface Filter extends LifeCycle {
    enum Result {
        ACCEPT,
        NEUTRAL,
        DENY
    }

    default Result getOnMismatch() {
        return Result.NEUTRAL;
    }

    default Result getOnMatch() {
        return Result.NEUTRAL;
    }

    default Result filter(Logger logger, Level level, Marker marker, String msg, Object... params) {
        return Result.NEUTRAL;
    }

    default Result filter(Logger logger, Level level, Marker marker, String message, Object p0) {
        return Result.NEUTRAL;
    }

    default Result filter(Logger logger, Level level, Marker marker, String message, Object p0, Object p1) {
        return Result.NEUTRAL;
    }

    default Result filter(Logger logger, Level level, Marker marker, String message, Object p0, Object p1, Object p2) {
        return Result.NEUTRAL;
    }

    default Result filter(Logger logger, Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3) {
        return Result.NEUTRAL;
    }

    default Result filter(Logger logger, Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4) {
        return Result.NEUTRAL;
    }

    default Result filter(Logger logger, Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5) {
        return Result.NEUTRAL;
    }

    default Result filter(Logger logger, Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5, Object p6) {
        return Result.NEUTRAL;
    }

    default Result filter(Logger logger, Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5, Object p6, Object p7) {
        return Result.NEUTRAL;
    }

    default Result filter(Logger logger, Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5, Object p6, Object p7, Object p8) {
        return Result.NEUTRAL;
    }

    default Result filter(Logger logger, Level level, Marker marker, String message, Object p0, Object p1, Object p2, Object p3, Object p4, Object p5, Object p6, Object p7, Object p8, Object p9) {
        return Result.NEUTRAL;
    }

    default Result filter(Logger logger, Level level, Marker marker, Object msg, Throwable t) {
        return Result.NEUTRAL;
    }

    default Result filter(Logger logger, Level level, Marker marker, Message msg, Throwable t) {
        return Result.NEUTRAL;
    }

    default Result filter(LogEvent event) {
        return Result.NEUTRAL;
    }
}
