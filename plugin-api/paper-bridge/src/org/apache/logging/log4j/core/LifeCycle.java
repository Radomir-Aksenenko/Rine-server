package org.apache.logging.log4j.core;

/**
 * Minimal Log4j 2.x {@code LifeCycle} interface for plugin log filters.
 */
public interface LifeCycle {
    enum State {
        INITIALIZING,
        INITIALIZED,
        STARTING,
        STARTED,
        STOPPING,
        STOPPED
    }

    State getState();

    void initialize();

    void start();

    void stop();

    boolean isStarted();

    boolean isStopped();
}
