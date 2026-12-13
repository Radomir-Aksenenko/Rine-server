package org.apache.logging.log4j.core.filter;

import org.apache.logging.log4j.core.Filter;

/**
 * Minimal Log4j 2.x {@code AbstractFilter} base class for plugins that extend it instead of
 * implementing {@link Filter} directly.
 */
public abstract class AbstractFilter implements Filter {
    protected final Result onMatch;
    protected final Result onMismatch;
    private volatile State state = State.INITIALIZED;

    protected AbstractFilter() {
        this(Result.NEUTRAL, Result.NEUTRAL);
    }

    protected AbstractFilter(Result onMatch, Result onMismatch) {
        this.onMatch = onMatch != null ? onMatch : Result.NEUTRAL;
        this.onMismatch = onMismatch != null ? onMismatch : Result.NEUTRAL;
    }

    @Override
    public State getState() {
        return state;
    }

    @Override
    public void initialize() {
        state = State.INITIALIZED;
    }

    @Override
    public void start() {
        state = State.STARTED;
    }

    @Override
    public void stop() {
        state = State.STOPPED;
    }

    @Override
    public boolean isStarted() {
        return state == State.STARTED;
    }

    @Override
    public boolean isStopped() {
        return state == State.STOPPED;
    }

    @Override
    public final Result getOnMatch() {
        return onMatch;
    }

    @Override
    public final Result getOnMismatch() {
        return onMismatch;
    }
}
