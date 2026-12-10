# План доведения Rine-server до продакшен-уровня

Обновлено: 2026-12-06.

План составлен по итогам полного аудита кодовой базы `Rine-server` и выстроен в соответствии с иерархией приоритетов из [PHILOSOPHY.md](PHILOSOPHY.md):
1. **Паритет с ванилой 26.3** (наблюдаемый результат, тайминги, порядок событий).
2. **Скорость под капотом** (бюджет тика 50 мс, 500–1000 игроков, zero-alloc горячий путь, I/O вне тика, 0 паник).
3. **Архитектурная чистота** (`deslop-please`, глубокие модули и узкие интерфейсы).

Перед правкой любой ванильной механики сверяемся с исходниками `Paper-26.3/paper-server/src/minecraft/java/net/minecraft/` (игнорируя метки `// Paper`, `// CraftBukkit`, `// Spigot`). Порт `25565` не трогаем — все тестовые запуски и боты только на других портах (например, `25570`).

---

## Фаза 0. Стабилизация базы и гигиена CI (блокеры)

**Цель:** вернуть проект в зелёное состояние (сборка, тесты, архитектурный линтер) перед крупными правками.

1. **Починить падающий тест плагинов и полный прогон тестов**:
   - Исправить причину падения `paper_26_3_and_hello_plugins_end_to_end` в `crates/rine-plugin/tests/jvm.rs:105` (`expected paper-demo.jar Adventure BroadcastComponent, got [Broadcast("Привет, Tester!")]`).
   - Проверить время выполнения всех тестов по крейтам (`rine-protocol`, `rine-data`, `rine-command`, `rine-plugin`, `rine-world`, `rine-worldgen`, `rine-server`, `rine-testbot`) и выявить зависающий/сверхдолгий тест, из-за которого `cargo test --workspace` висел >7 минут.
2. **Устранить 2 новые ошибки `deslop-please`**:
   - Разорвать рост цикла в `rine_server::game` (вернуться с 25 модулей / 1660 элементов минимум к baseline `.deslop-please.allow`, без дописывания нового долга в `.deslop-please.allow`).
   - Проверить 2 уже закрытые записи, о которых сообщил `deslop-please`, и сузить baseline (`deslop-please --lang rust --update-allow .deslop-please.allow`).
3. **Разобрать рабочее дерево и предупреждения**:
   - Определиться с незакоммиченными правками (`rine-plugin`, `plugin-api`, `legacy_datafix.rs`, удалённый `docs/audit/`).
   - Провести ревизию 426 предупреждений компилятора (убрать реальный `dead_code` и неиспользуемые ветки, не маскируя их через `#[allow(...)]`).

**Критерий приёмки Фазы 0:** `cargo test --workspace` зелёный, `deslop-please --lang rust --allow .deslop-please.allow` выдаёт 0 ошибок.

---

## Фаза 1. Изоляция измерений и честное прохождение Minecraft до конца

**Цель:** игрок может пройти весь ванильный цикл (Обычный мир -> Незер -> Иссушитель -> Stronghold -> Дракон Края -> титры -> Город Края -> Элитры) без критических багов и межмировых утечек.

### 1.1. Изоляция измерений (`DimensionId`)
- **`ItemIndex`**: добавить проверку `dim` в `merge_items` и `pickup` (`crates/rine-server/src/game/entity.rs:1751-1858`), либо хранить сетку/бакеты с ключом `(dim, cx, cz)`.
- **`PlayerIndex`**: фильтровать по `dim` во всех 8 методах поиска в `crates/rine-server/src/game/ai/sense.rs:464-772` (`nearest_tempting`, `nearest_player`, `nearest_visible_player`, `nearest_any_player_d2`, `any_looking_at`, `nearest_swimming_player`, `any_scary_to_armadillo`, `nearest_holding`).
- **`MobSpatialGrid`**: добавить поле `dim: DimensionId` в `MobSnap` и фильтрацию в `crates/rine-server/src/game/ai/spatial.rs:24-33` и `crates/rine-server/src/game/entity.rs:1145`.
- **`EffectHost`**: убрать хардкод `DimensionId::Overworld` в `sound_near`, `spawn_item_at`, `spawn_xp_at`, `process_mob_blasts`, `process_mob_blasts_power` (`crates/rine-server/src/game/entity.rs:423-462`), прокидывать фактический `dim` сущности из всех мест вызова в `crates/rine-server/src/game/ai/systems/effects.rs`.

### 1.2. Бой с Драконом Края
- **Стрельба по кристаллам Края**: расширить трассировку снарядов в `crates/rine-server/src/game/ai/spatial.rs:215`, чтобы стрелы, трезубцы, снежки и яйца поражали `UtilityKind::EndCrystal` и вызывали их взрыв.
- **Счётчик кристаллов**: передавать реальное количество живых `EndCrystal` в `st.tick(...)` вместо `0` (`crates/rine-server/src/game/ai/behaviors/boss_live.rs:372`).
- **Многочастные хитбоксы и фазы**: подключить `ender_dragon_part_damage` (`crates/rine-server/src/game/ai/behaviors/bosses/dragon.rs:232-257`) в живую обработку ближнего боя (`crates/rine-server/src/game/interact.rs:1125-1200`) и снарядов (`crates/rine-server/src/game/ai/systems/effects.rs:736-754`) — множитель x4 в голову, рикошет/иммунитет к стрелам на подиуме, принудительный `Takeoff` при 25% урона.
- **Огненные шары и ломание блоков**: пробросить `dout.spawn_fireball_at_player` в `BehaviorTickOut` (`crates/rine-server/src/game/ai/behaviors/boss_live.rs:358-406`) и убрать ограничение `break_blocks.first()` (1 блок/тик) в `crates/rine-server/src/game/ai/behaviors/boss_live.rs:393-395`.

### 1.3. Хранитель (Warden), Эллей и мировые события
- **Появление Хранителя**: вызывать `WardenState::start_emerging()` в `try_summon_warden` (`crates/rine-server/src/game/blocks/sculk.rs:1729-1742`), чтобы Warden вылезал из земли с анимацией, а не спавнился сразу в `Standing`.
- **Вибрации для Warden и Allay**: подключить `register_vibration_listener`, `unregister_vibration_listener` и `emit_game_event` (`crates/rine-server/src/game/ai/systems/world_events/mod.rs:105-128`) к жизненному циклу Warden/Allay и источникам игровых событий (убрать ранний выход в `crates/rine-server/src/game/handle.rs:1279` и `crates/rine-server/src/game/blocks/sculk.rs:1185` при пустом списке скалк-блоков).
- **Спавн и сложность**: в `HostSpawnerView` (`crates/rine-server/src/game/ai/systems/world_events/runtime.rs:116-138`) заменить заглушки `is_in_swamp_hut -> false` и табличной сложности на реальную проверку структуры хижины ведьмы и `world.local_difficulty_at(...)`.

**Критерий приёмки Фазы 1:** юнит- и интеграционные тесты на межмировую изоляцию, стрельбу по кристаллам, фазы Дракона, появление Warden и вибрации; ручной сквозной проход игры от старта до титров и элитр.

---

## Фаза 2. Мелкие анимации, VFX/SFX и полнота генерации миров

**Цель:** довести «ощущение ванилы» до мелких деталей, которые игроки замечают сразу.

1. **Боевые и сущностные анимации**:
   - Отправлять `C_SWING_ANIMATION` (`frame_swing`) при ближних атаках мобов (`crates/rine-server/src/game/ai/`).
   - Сбрасывать `p.attack_ticks = 0` при пустом ударе `S_PUNCH` (`crates/rine-server/src/game/handle.rs:591-596`), как в `ServerGamePacketListenerImpl.java:2759`.
   - Вызывать `out::hurt_animation` (`C_HURT_ANIMATION`) при получении урона сущностями.
2. **Частицы и звуки**:
   - Добавить частицы разрушения и звук `entity.ender_eye.death` при расколе Ока Края (`survive == false` в `crates/rine-server/src/game/ai/systems/effects.rs:1051-1056`).
   - Сверить по ванильным исходникам и доподключить серверные звуки шагов (`block.*.step` для сущностей) и серверные частицы (где клиент не рисует их сам).
3. **Golden-сверка декорации и структур Незера и Края**:
   - Расширить `crates/rine-worldgen/tests/multidim_golden.rs` с одного только `generate_carved` до полной декорации и размещения структур (Fortress, Bastion, End City) против `server-26.3.jar`.

**Критерий приёмки Фазы 2:** 0 расхождений в golden-тестах Незера/Края, все перечисленные пакеты анимаций/FX подтверждены тестами и `rine-testbot --expect-clean`.

---

## Фаза 3. Строгое соответствие `PHILOSOPHY.md` (горячий путь, надёжность, архитектура)

**Цель:** закрыть все нарушения разделов 1, 4 и 5 философии.

### 3.1. Убрать синхронный I/O с потока тика
- **POI**: перевести `poi.flush_all()` (`crates/rine-server/src/game/world.rs:1552`) на снимок грязных секций в памяти и фоновую запись в `IO_SAVE_POOL`.
- **Scoreboard**: перевести `scoreboard::save` (`crates/rine-server/src/game/mod.rs:628`, `crates/rine-server/src/game/cmd/commands/scoreboard/persist.rs:30-65`) на сериализацию снапшота и запись через `IO_SAVE_POOL`.
- **Advancements и Stats**: перевести `advancements::save_for` (`crates/rine-server/src/advancements/mod.rs:946`) и `stats::save_for` (`crates/rine-server/src/components/stats.rs:583`) с `std::thread::spawn` на `IO_SAVE_POOL` (иначе при 1000 игроков автосохранение создаёт до 2000 потоков ОС).

### 3.2. Ноль `panic!` / `.expect()` на тике и в командах (`panic = "abort"`)
- Переписать `node_of`, `ctx_arg` и 19 методов доступа `Ctx` в `crates/rine-server/src/game/cmd/mod.rs:142-630`, `nbt_ref` в `crates/rine-server/src/game/cmd/commands/item_ops/data.rs:735`, `GameRules::index` в `crates/rine-server/src/game/cmd/commands/core/gamerule.rs:124` и `stub()` в `crates/rine-server/src/game/cmd/commands/misc/mod.rs:39` на возврат `CmdResult` / `CmdError`.
- Проверить остальные не-тестовые `.unwrap()`/`.expect()` в `crates/rine-server/src/game/` (в частности `actions.rs`, `blockent.rs`, `containers.rs`) и убрать любые паники, достижимые от ввода игрока или состояния мира.

### 3.3. Честный учёт долгов и архитектурные волны
- Решить судьбу упрощений экспозиции взрывов в `crates/rine-server/src/game/explosion.rs:8-16`: либо довести до точного ванильного расчёта с быстрой структурой данных, либо оформить как opt-in настройку и записать в [PHILOSOPHY.md](PHILOSOPHY.md) §5 / [PERF-DEBT.md](PERF-DEBT.md).
- Обновить устаревшие записи в [PHILOSOPHY.md](PHILOSOPHY.md) (строка 145 — закрытый `neighbors.rs`) и stale-комментарий `TODO(entities)` в `crates/rine-server/src/game/blocks/misc.rs:9`.
- Последовательно закрыть Волны 2–4 из [ARCH-DEBT.md](ARCH-DEBT.md) (развязка `redstone`, `cmd`, `rine-worldgen`, выделение узких контекстов из `&mut Game` с сохранением точного порядка фаз `Game::do_tick`).

**Критерий приёмки Фазы 3:** 0 синхронных файловых операций на тике, 0 достижимых паник в `game/` и `cmd/`, `RINE_PROFILE` без спайков на автосохранении при 200+ ботах.

---

## Фаза 4. Совместимость со старыми мирами и сохранениями

**Цель:** можно взять старый ванильный мир (1.12.2, 1.16.5, 1.18.2, 1.20.4, 1.21.x), подложить в Rine и загрузить без потери блоков, сундуков, инвентарей и брони.

1. **Подключить уже написанные апгрейдеры в `rine-server`**:
   - Встроить вызов `FileFixerUpper` / `WorldUpgrader` (`crates/rine-world/src/saved/datafix.rs:184-367`) при открытии старого мира.
   - Встроить `upgrade_entity_chunk_nbt` при загрузке чанков сущностей и `upgrade_player_nbt` (`crates/rine-world/src/saved/datafix.rs:122-150`) в `crates/rine-server/src/playerdata.rs`.
2. **Полная миграция данных игроков**:
   - Добавить в `crates/rine-server/src/playerdata.rs:433-466` fallback-чтение классического `playerdata/<uuid>.dat` (помимо 26.3 `players/data/<uuid>.dat`).
   - В `upgrade_player_nbt` мигрировать старые слоты `Inventory` (`Slot` `100..=103` броня и `-106` левая рука) в 26.3 compound `equipment` (`feet`, `legs`, `chest`, `head`, `offhand`), чтобы `playerdata::from_nbt` их не отбрасывал.
3. **Полнота Flattening (1.12 -> 1.13+)**:
   - Довести `flatten_1_12_block` (`crates/rine-world/src/saved/legacy_datafix.rs:29-219`) со ~95 ID до всех 253 числовых ID и метаданных (`Data` -> blockstate-свойства) по ванильной `ChunkPalettedStorageFix`, а `fix_entity_id_ver` — до полной таблицы переименований сущностей.
4. **Интеграционные тесты**:
   - Набор фикстур реальных чанков и `playerdata` версий 1.12.2, 1.16.5, 1.18.2, 1.20.4, 1.21.4 -> проверка сохранности блоков, контейнеров, чар, брони и левой руки.

*Примечание:* поддержка старых клиентов (ниже 26.3 / протокол 777) в самом ядре противоречит философии «один эталон 26.3»; для этого в экосистеме Minecraft используется прокси-слой (Velocity + ViaVersion), либо выносится в отдельный крейт/плагин.

---

## Фаза 5. Плагинная система (Bukkit / Paper / NMS)

Реализация «всех плагинов мира» — это отдельный крупный проект, поэтому фаза разделена на 3 последовательных рубежа.

### Рубеж 5A. Довести текущий мост до рабочего состояния (собственные и лёгкие Bukkit/Paper плагины)
- Подключить `set_query_handler` и `set_section_reader` в `crates/rine-server/src/game/plugins.rs:17-35` (чтобы `Block.getType()`, `Chunk.isLoaded()`, `LevelChunkSection` реально работали).
- Регистрировать `plugins.commands()` при старте в `crates/rine-server/src/game/mod.rs:408`, а не только в `/reload`.
- Эмитить `ServerTick` (оживит `BukkitScheduler.runTaskTimer`) и `Move` из `rine-server`.
- Подключить 9 готовых, но мёртвых `emit_*` хелперов из `crates/rine-server/src/game/plugins.rs:635-825` и их обработчики в `plugin-api/paper-bridge/src/rine/host/Host.java`.
- Починить диспетчеризацию Paper `AsyncChatEvent` (`plugin-api/paper-bridge/src/rine/host/Host.java:221-339`).
- Исправить `Action::SendTitle` (отправлять title/subtitle, а не `action_bar`) и реализовать 8 no-op действий (`AddPotionEffect`, `ClearPotionEffects`, `SetPlayerExp`, `RemoveEntity`, `SetEntityVelocity`, `SendPluginMessage`, `ShowBossBar`, `HideBossBar` в `crates/rine-server/src/game/plugins.rs:502-509`).

### Рубеж 5B. Совместимость с массовыми Bukkit/Paper-плагинами (Vault, LuckPerms, EssentialsX, WorldEdit)
- **Ядро Bukkit/Paper API**: `OfflinePlayer`, `PermissibleBase`/`PermissionAttachment`, иерархия `Entity`/`LivingEntity`/`Monster`/`Projectile`, `BlockData` + `Bukkit.createBlockData`, `BlockState`/TileEntities, `PersistentDataContainer`, полноценный `PlayerInventory` (броня, offhand, курсор), `ScoreboardManager`, `BossBar`, `ChunkSnapshot`, `World.getMinHeight/getMaxHeight/getBiome`.
- **Загрузчик**: загрузка Maven-зависимостей из `libraries:` в `plugin.yml`, порядок загрузки `depend`/`softdepend`/`loadbefore`, `paper-plugin.yml` `bootstrapper` и `PluginClassLoaderGroup`.
- **События**: `AsyncPlayerPreLoginEvent`, `PlayerLoginEvent`, `PlayerInteractEvent`, `PlayerInteractEntityEvent`, `PlayerTeleportEvent`, `PlayerRespawnEvent`, `PlayerDeathEvent`, `EntityDamageByEntityEvent`, `InventoryClickEvent`/`Open`/`Close`, `ChunkLoadEvent`/`UnloadEvent`, `EntityExplodeEvent`.
- **Честная диагностика**: заменить тихие `null`/`0` в `plugin-api/paper-bridge/src/rine/paper/Proxies.java:74-90` на логирование неподдерживаемых вызовов (в debug-режиме), чтобы сразу видеть, чего не хватает конкретному плагину.

### Рубеж 5C. Продвинутый NMS/Packet-уровень (ProtocolLib, FAWE, Citizens)
- Полный NMS-фасад под произвольную рефлексию Mojang-классов требует эмуляции сотен внутренних классов Paper/NMS.
- Реалистичный путь: вместо копирования всех внутренностей Mojang — сделать официальные адаптеры под **PacketEvents** (уже есть перехват Netty-пакетов в `RineNettyChannel`), расширить `PacketCodec` на все игровые пакеты и точечно закрывать реальные вызовы по списку целевых плагинов.

---

## Фаза 6. Финальная приёмка и нагрузочная верификация

1. `cargo test --workspace` — 100% зелёный.
2. `deslop-please --lang rust --allow .deslop-please.allow` — 0 новых ошибок, актуализированный [ARCH-DEBT.md](ARCH-DEBT.md).
3. Golden-сверки: `tools/noise-golden/run.sh` (Overworld + Nether + End) и `tools/cmdtree/golden.py` против ванильного 26.3 на порту `25566`.
4. Нагрузка: `cargo run --release -p rine-testbot -- 127.0.0.1:25570 --bots 200 --walk --seconds 30 --expect-clean` + `bench_tnt` + профиль тика `RINE_PROFILE` (стабильные 20 TPS, без спайков при автосохранении).
5. Живой чеклист: вход с ванильного клиента 26.3 -> выживание -> Незер -> Иссушитель -> Дракон Края -> титры -> Город Края -> загрузка старого мира -> работа целевых плагинов.
