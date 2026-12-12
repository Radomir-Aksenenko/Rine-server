package io.papermc.paper.plugin.lifecycle.event.types;

import io.papermc.paper.plugin.bootstrap.BootstrapContext;
import io.papermc.paper.plugin.lifecycle.event.LifecycleEvent;
import io.papermc.paper.plugin.lifecycle.event.LifecycleEventOwner;
import io.papermc.paper.plugin.lifecycle.event.handler.LifecycleEventHandler;
import io.papermc.paper.plugin.lifecycle.event.handler.configuration.MonitorLifecycleEventHandlerConfiguration;
import io.papermc.paper.plugin.lifecycle.event.handler.configuration.PrioritizedLifecycleEventHandlerConfiguration;
import io.papermc.paper.plugin.lifecycle.event.registrar.ReloadableRegistrarEvent;
import io.papermc.paper.registry.RegistryKey;
import io.papermc.paper.tag.PostFlattenTagRegistrar;
import io.papermc.paper.tag.PreFlattenTagRegistrar;

/**
 * ServiceLoader SPI for `io.papermc.paper.plugin.lifecycle.event.types.LifecycleEventTypeProvider`
 * required by `LifecycleEvents.<clinit>`.
 */
public final class RineLifecycleEventTypeProvider implements LifecycleEventTypeProvider {
    public static final class RineHandlerConfig<O extends LifecycleEventOwner, E extends LifecycleEvent>
        implements PrioritizedLifecycleEventHandlerConfiguration<O>, MonitorLifecycleEventHandlerConfiguration<O> {
        private final String eventName;
        private final LifecycleEventHandler<? super E> handler;
        private int priority = 0;
        private boolean monitor = false;

        RineHandlerConfig(String eventName, LifecycleEventHandler<? super E> handler) {
            this.eventName = eventName;
            this.handler = handler;
        }

        public String eventName() { return eventName; }
        public LifecycleEventHandler<? super E> handler() { return handler; }
        public int priorityValue() { return priority; }
        public boolean isMonitor() { return monitor; }

        @Override
        public PrioritizedLifecycleEventHandlerConfiguration<O> priority(int priority) {
            this.priority = priority;
            return this;
        }

        @Override
        public RineHandlerConfig<O, E> monitor() {
            this.monitor = true;
            return this;
        }
    }

    @Override
    public <O extends LifecycleEventOwner, E extends LifecycleEvent> LifecycleEventType.Monitorable<O, E> monitor(
        String name, Class<? extends O> ownerType
    ) {
        return new LifecycleEventType.Monitorable<>() {
            @Override public String name() { return name; }
            @Override
            public MonitorLifecycleEventHandlerConfiguration<O> newHandler(LifecycleEventHandler<? super E> handler) {
                return new RineHandlerConfig<>(name, handler);
            }
        };
    }

    @Override
    public <O extends LifecycleEventOwner, E extends LifecycleEvent> LifecycleEventType.Prioritizable<O, E> prioritized(
        String name, Class<? extends O> ownerType
    ) {
        return new LifecycleEventType.Prioritizable<>() {
            @Override public String name() { return name; }
            @Override
            public PrioritizedLifecycleEventHandlerConfiguration<O> newHandler(LifecycleEventHandler<? super E> handler) {
                return new RineHandlerConfig<>(name, handler);
            }
        };
    }

    @Override
    public TagEventTypeProvider tagProvider() {
        return new TagEventTypeProvider() {
            @Override
            public <T> LifecycleEventType.Prioritizable<BootstrapContext, ReloadableRegistrarEvent<PreFlattenTagRegistrar<T>>> preFlatten(
                RegistryKey<T> registryKey
            ) {
                return prioritized("tag_pre_flatten:" + registryKey.key().asString(), BootstrapContext.class);
            }

            @Override
            public <T> LifecycleEventType.Prioritizable<BootstrapContext, ReloadableRegistrarEvent<PostFlattenTagRegistrar<T>>> postFlatten(
                RegistryKey<T> registryKey
            ) {
                return prioritized("tag_post_flatten:" + registryKey.key().asString(), BootstrapContext.class);
            }
        };
    }
}
