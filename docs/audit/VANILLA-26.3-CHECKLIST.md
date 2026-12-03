# Мастер-чеклист паритета Rine-server с Vanilla Minecraft Java 26.3

Дата аудита: 2026-12-02.
Эталон: `Paper-26.3/paper-server/src/minecraft/java/net/minecraft/` (без патчей `// Paper`, `// CraftBukkit`, `// Spigot`), `vanilla-data/generated/reports/` (протокол 777, 260 пакетов, 161 `EntityType`, 49 `BlockEntityType`, 122 `DataComponentType`, 59 `GameRules`, 92 dedicated-команды / 1416 исполняемых узлов `tree.json`).
Верификация: все 7 доменных отчётов независимо проверены по фактическому коду Rust (`crates/`) и исходникам ванильной Java (`Paper-26.3/`).

---

## 1. Сводная таблица по доменам

| # | Домен | Файл чеклиста | Missing | Stub | Partial | Всего задач | Статус верификации |
|---|---|---|---:|---:|---:|---:|---|
| 1 | Протокол, сеть, auth, жизненный цикл, конфиг, чат, RCON/Query | [proto-net.md](gap-26.3/proto-net.md) | 85 | 18 | 50 | 153 | Verified |
| 2 | Мир, генерация, чанки, Anvil, SavedData, свет, погода, граница, GameRules, порталы | [world-gen.md](gap-26.3/world-gen.md) | 28 | 13 | 43 | 84 | Verified |
| 3 | Блоки, 49 Block Entities, жидкости, редстоун, поршни, раздатчики, взрывы, сколк | [blocks-redstone.md](gap-26.3/blocks-redstone.md) | 19 | 2 | 38 | 59 | Verified |
| 4 | Сущности, 161 EntityType, ИИ, спавн, торговля, транспорт, снаряды | [entities-ai.md](gap-26.3/entities-ai.md) | 26 | 11 | 134 | 171 | Verified |
| 5 | Предметы, 122 Data Components, инвентари, рецепты, лут-таблицы, чары, зелья | [items-inv.md](gap-26.3/items-inv.md) | 87 | 3 | 53 | 143 | Verified |
| 6 | Игрок, движение, античит, бой, 40 эффектов, 40 атрибутов, достижения, статистика, скорборды | [player-combat.md](gap-26.3/player-combat.md) | 33 | 0 | 52 | 85 | Verified |
| 7 | 92 команды, парсеры/селекторы/SNBT, функции, датапаки, реестры, предикаты, плагины, долги | [cmds-data.md](gap-26.3/cmds-data.md) | 17 | 7 | 52 | 76 | Verified |
| — | Кросс-доменные слепые зоны (выявлены при верификации, см. раздел 4) | Этот файл | 4 | 0 | 0 | 4 | Added |
| **Итого** | **Все домены (сырое число чекбоксов, включая междоменные проекции)** | | **299** | **54** | **422** | **775** | |

> **Итоговый статус паритета (обновлён 2026-12-03 после полного скептического аудита и Волн 1–3):** закрыты все выявленные при глубокой ревизии кода P0–P3 пробелы и «неподключённые» подсистемы по всем 7 доменам (порядок фаз `ServerLevel::tick`, безопасность `S_MOVE_VEHICLE`/`gametest`/signed-chat Mojang CA, 68 методов JSON-RPC, асинхронный HTTP `TextFilter`, реконфигурация Play <-> Configuration, живые боссы и 26.3-сущности, рейды и кастомные спаунеры, 14 ездовых мобов и поводки, мульти-измерительность, персистентность Anvil/BE/карт/игроков, `FeatureFlags`, единая таблица 43 чар, off-tick профилирование). Baseline `.deslop-please.allow` удержан на `71` записи (0 новых ошибок).
>
> **Честный остаток (~5–7%, за рамками ядра 26.3-геймплея):**
> - Генерация Незера и Энда работает в быстром single-chunk режиме (без 3x3 cross-chunk golden-паритета `Pipeline`, который полностью работает для Overworld).
> - `DataFixer` покрывает актуальные миграции схем и `DataVersion` при загрузке Anvil, но не воспроизводит все 400+ исторических правил конвертации миров 1.12–1.20.
> - Не реализованы произвольные пользовательские измерения из датапаков (`dimension` / `dimension_type` JSON сверх трёх ванильных) и полный интерпретатор JSON `EnchantmentEffectComponents` (ванильные 43 чары работают нативно в коде).
> - В `cmds-data.md` остаются 3 внутренних пункта рефакторинга `ARCH-DEBT` (см. [docs/ARCH-DEBT.md](../ARCH-DEBT.md)).

> Примечание о верификации `world-gen.md` (строка 101): в `crates/rine-server/src/game/cmd/commands/world.rs` ID `START_RAINING (1)` и `STOP_RAINING (2)` действительно инвертированы в `sync_weather_to` (`world.rs:393-401`) и при смене измерения (`dimension/mod.rs:241`), однако ветка `advance_weather:490` (`if was_raining { 2 } else { 1 }`) совпадает с ванильным `ServerLevel.java:1301-1305` — её инвертировать не нужно.

---

## 2. Рекомендуемый порядок выполнения (Фазы и зависимости)

Порядок выстроен так, чтобы закрывать сначала базовые системные баги и фундаментные подсистемы, от которых зависят десятки задач в других доменах. Агент может двигаться строго сверху вниз по фазам, закрывая пункты в доменных файлах и отмечая `[x]`.

### Фаза 0 — Критические регрессии, мульти-измерительные баги и быстрые паритетные правки
Задачи, которые ломают базовый геймплей или создают утечки памяти / рассинхрон прямо сейчас, но не требуют новой архитектуры:
1. **Мульти-измерительность (Nether / End)**:
   - Выгрузка простаивающих чанков Незера и Энда (`world-gen.md`: `unload_idle` для `nether`/`end`).
   - Индексация `containers::State` по `(DimensionId, BlockPos)`, тики контейнеров, спаунеров, плит/растяжек, случайных тиков, падающих блоков, `/data`, `/place`, `/playsound`, `/forceload`, `execute if block/blocks`, дроп лута и XP при смерти игрока в правильном измерении (`blocks-redstone.md` §2, `world-gen.md` §3, `player-combat.md` §3, `cmds-data.md` §1.3).
   - Порог пустоты `VOID_Y = min_y - 64` и `crit_terrain_ok` по измерению игрока (`player-combat.md` §3).
2. **Сетевые и протокольные баги**:
   - Исправление `hashed_seed` (SHA-256) и флагов `C_LOGIN` / `CommonPlayerSpawnInfo` (`isHardcore`, `reducedDebugInfo`, `showDeathScreen`, `doLimitedCrafting`, `lastDeathLocation`, `previousGameType`) (`world-gen.md` §1, §6).
   - Инверсия `START_RAINING`/`STOP_RAINING` в `sync_weather_to` и `dimension/mod.rs:241`, рассылка погоды только в измерения с `hasSkyLight` (`world-gen.md` §5).
   - `C_TICKING_STEP` синхронизация, ускорение `/tick sprint`, KeepAlive по реальному времени, `/save-off`, `config.difficulty`, `/deop` с `ops.txt`, `marker` не шлётся в `track.rs` (`proto-net.md` §8, §10, §11, §12, `entities-ai.md` §8.7).
   - Исправление квадратичного шага в `resolve_gateway_destination` (`world-gen.md` §7) и `zoglin` `forbid_mask` (`entities-ai.md` §8.3).
3. **Быстрые боевые и инвентарные баги**:
   - `Team.friendlyFire`, `deathMessageVisibility`, `collisionRule` (`player-combat.md` §9).
   - `binding_curse` в `containers.rs`, `vanishing_curse` при смерти, `SlimeBlock` с приседанием, `Unbreaking` в `durability.rs` и элитрах, урон в Creative от `out_of_world`/`generic_kill`, `S_PLAYER_ABILITIES` в Spectator (`player-combat.md` §1–§3, `items-inv.md` §2).
   - Убрать `fs::write` из игрового тика для `ops/whitelist/bans` и синхронный I/O в `packs.rs`/`function.rs` (`proto-net.md` §8, `cmds-data.md` §4).

### Фаза 1 — Фундамент данных: Data Components, Персистентность, Датапаки, Предикаты и Лут
Подсистемы-разблокировщики, от которых зависят почти все последующие фичи:
1. **122 `DataComponentType` (wire + NBT + runtime)** (`items-inv.md` §1):
   - Добить 4 отсутствующих wire-кодека (`brewing_fuel`, `enchantable`, `instrument`, `repairable`) и 46 отсутствующих `ComponentIds` (включая `attribute_modifiers`, `tool`, `can_break`, `can_place_on`, `profile`, `lodestone_tracker`, `kinetic_weapon`, `piercing_weapon`, `attack_range`, `damage_resistant`, `cooking_fuel`, `compostable`, варианты мобов).
   - Подключить `result.components` в `containers.rs` (разблокирует `suspicious_stew`), `effective_max_stack`, `max_damage`, `equippable`, `glider`, сохранение `ComponentVal::Wire(_)`.
2. **Персистентность мира и игрока (`Anvil` + `SavedData` + `playerdata`)** (`world-gen.md` §3, `cmds-data.md` §8):
   - `Anvil`: сохранение/чтение `block_ticks`, `fluid_ticks`, `structures` (`starts`/`References`), `InhabitedTime`, `LastUpdate`, `OCEAN_FLOOR`, догенерация не-`full` чанков.
   - `SavedData`: `ender_dragon_fight.dat`, `map_<id>.dat` + `idcounts.dat`, `chunks.dat` (per-dimension), `random_sequences.dat`, `stopwatches.dat`, `scheduled_events.dat`, per-dimension `world_border.dat`, `wandering_trader.dat`, `raids.dat`.
   - `playerdata`: `abilities`, `previousPlayerGameType`, `LastDeathLocation`, `RootVehicle`, `recipeBook`, `Air`, `FallDistance`, `Motion`, `warden_spawn_tracker`, `entered_nether_pos`, `attributes`.
3. **Датапаки, динамические реестры, теги, предикаты и таблицы лута** (`cmds-data.md` §4–§5, `items-inv.md` §4.3):
   - `.zip` датапаки, `DataPacks` в `level.dat`, динамические `WORLD_REGISTRIES` / `RELOADABLE_REGISTRIES` / теги + `C_UPDATE_TAGS` при `/reload`.
   - Движок `LootItemCondition` (все 20 условий) и `LootItemFunction` (все 42 функции, убрать заглушки `enchant_randomly`, `enchant_with_levels`, `exploration_map`) — разблокирует `/execute if predicate`, `@e[predicate=...]`, `/item modify`, `/loot`, сундуки, `Vault`, дроп мобов, бартер пиглинов.

### Фаза 2 — Инфраструктура мира: Чанк-тикеты, POI, Инкрементальный свет, Граница мира, Worldgen
1. **Система билетов чанков (`TicketStorage`, `DistanceManager`, `FullChunkStatus`)** (`world-gen.md` §3, §7): `PLAYER`, `FORCED`, `PORTAL` (300 тиков), `ENDER_PEARL`, `DRAGON`.
2. **Система POI (`PoiManager`, `poi/r.*.mca`)** (`world-gen.md` §3, §7, `entities-ai.md` §1, `cmds-data.md` §1.3): разблокирует поиск незагруженных Незер-порталов, `/locate poi`, расписание/кровати/рабочие места жителей, ульи, громоотводы.
3. **Инкрементальный движок света (`SkyLightEngine`, `BlockLightEngine`)** (`world-gen.md` §4): крайние секции `-1`/`n_sec`, фикс `light_complete` в `ensure_chunk`, `ChunkSkyLightSources`, `useShapeForLightOcclusion` из данных.
4. **Граница мира и сложность** (`world-gen.md` §5): физическая коллизия и запрет стройки за границей, per-dimension границы, `difficulty.locked`, Hardcore, Peaceful-очистка враждебных мобов, региональная сложность по `InhabitedTime`.
5. **Worldgen и пресеты** (`world-gen.md` §1–§2): пресеты `flat`, `debug`, `amplified`, `large_biomes`, `single_biome_surface`, `WorldOptions` (`bonus_chest`, `generate_structures`), `nether_cave` карвер, ванильные декораторы Незера и Энда, 4 недостающих `Feature`, 5 `DensityFunction`, `Blender`/`BlendingData`, `/locate structure` в Незере/Энде.

### Фаза 3 — Блоки, Block Entities, Редстоун и `GameEvent`
1. **Недостающие и частичные Block Entities** (`blocks-redstone.md` §1): `Conduit`, `CreakingHeart`, `DecoratedPot`, `SculkCatalyst`/`SculkSpreader`, `PotentSulfur` (26.3), `Shelf` (26.3), `CopperGolemStatue` (26.3), `Beehive`, `TrialSpawner`, `Vault`, `EndGateway`, `Banner`, `Skull`, `Bell`, `Piston` (`moveCollidedEntities`).
2. **Взаимодействие блоков и механики** (`blocks-redstone.md` §3–§5):
   - Стакающиеся/многогранные/сегментные блоки при размещении (`snow`, `candle`, `sea_pickle`, `pink_petals`/`wildflowers`/`leaf_litter`, `turtle_egg`, `multiface`, `pointed_dripstone`/`sulfur_spike`, `scaffolding`).
   - 16 категорий `DispenseItemBehavior`, `TargetBlock`, `WindCharge` (`TRIGGER_BLOCK`), котлы (бутылки/отмывание/эффекты), `InfestedBlock`, `IceBlock`, `PowderSnowBlock`, `Cauldron`, `fluids` (вёдра снега и мобов), урон взрывов по мобам и `waterlogged`.
   - Полное покрытие эмиссии 61 `GameEvent` (`blocks-redstone.md` §5, `player-combat.md` §10).

### Фаза 4 — Бой, Физика игрока, Античит, Эффекты, Прогрессия и Книга рецептов
1. **Боевая система и оружие 26.3** (`player-combat.md` §1–§3, `items-inv.md` §4–§5):
   - `MaceItem` (smash + `Density` + `Wind Burst`), `Spear` (`KineticWeapon` + `PiercingWeapon` + `Lunge`), `CombatTracker` + `C_PLAYER_COMBAT_ENTER/END`, `C_DAMAGE_EVENT` (`cause_id`/`direct_id`/`source_pos`), чары лука/арбалета/трезубца (`Power`, `Punch`, `Flame`, `Infinity`, `Piercing`, `Loyalty`, `Channeling`, `Impaling`), `DamageTypes`, `ExplosionKnockbackResistance`, `cramming`, `fly_into_wall`.
2. **Физика, копание и античит** (`player-combat.md` §1–§2):
   - `Player.getDestroySpeed` (Efficiency, Haste, Mining Fatigue, Aqua Affinity, `!on_ground`), серверная проверка `STOP_DESTROY_BLOCK`, `BLOCK_INTERACTION_RANGE`/`ENTITY_INTERACTION_RANGE`, `moved wrongly!`, `moved too quickly!`, `aboveGroundTickCount` (`allow-flight`), `can_break`/`can_place_on` в Adventure, Spectator camera (`C_SET_CAMERA`, `S_TELEPORT_TO_ENTITY`).
3. **Эффекты, атрибуты, достижения, статистика, Книга рецептов** (`player-combat.md` §4–§8, `items-inv.md` §3):
   - `hiddenEffect`, `bad_omen`/`raid_omen`/`trial_omen`/`hero_of_the_village`, `wind_charged`/`weaving`/`oozing`/`infested` на игроках, `turtle_helmet`, 4 моб-атрибута.
   - 32 недостающих `CriteriaTriggers`, предикаты критериев, награды `loot`/`recipes`/`function`, 41 недостающий `custom_stat`.
   - `ServerRecipeBook` (`C_RECIPE_BOOK_*`, `S_RECIPE_BOOK_*`, `S_PLACE_RECIPE`, `/recipe`, `KnowledgeBookItem`) и 3 спец-рецепта (`bannerduplicate`, `mapextending`, `shielddecoration`).

### Фаза 5 — Транспорт, Поводки, ИИ (`Brain`), Рейды и все 161 `EntityType`
1. **Транспорт и верховая езда** (`entities-ai.md` §5, `proto-net.md` §3–§4, `items-inv.md` §2):
   - Посадка игрока, `S_MOVE_VEHICLE`, `S_PADDLE_BOAT`, `S_PLAYER_INPUT` (WASD/jump/dismount), `S_PLAYER_COMMAND` (jump/open_inventory), `C_MOUNT_SCREEN_OPEN`, разрушение транспорта, контейнерные лодки/вагонетки, `furnace`/`spawner`/`command_block` minecarts, `detector_rail`, `EntityAttachment.PASSENGER`.
2. **Поводки и взаимодействия** (`entities-ai.md` §4, `items-inv.md` §4.4, §5):
   - `Leashable`, `LeashFenceKnotEntity`, `C_SET_ENTITY_LINK`, приручение лошадей/лам/наутилусов, броня волка/лошади/наутилуса, упряжь `happy_ghast`, специальное размножение (черепахи/лягушки/снифферы/мулы/`AgeLocked`).
3. **Фреймворк `Brain`, спавнеры событий и рейды** (`entities-ai.md` §1–§3):
   - `Brain` / `MemoryModuleType` / `SensorType` / `Activity` / `Schedule`, `NeutralMob`, `VibrationSystem` для `warden`/`allay`.
   - `PhantomSpawner`, `PatrolSpawner`, `WanderingTraderSpawner`, `CatSpawner`, `StructureSpawnOverride`, `Raids` + `Raid.raidEvent`.
   - Лечение `zombie_villager`, размножение/фермерство жителей, обмен госсипами.
4. **Доработка индивидуальных сущностей (133 типа из 161)** (`entities-ai.md` §8):
   - Приоритет 1: боссы (`ender_dragon` 11 фаз + 8 частей тела, `wither` броня), 26.3 сущности (`copper_golem`, `happy_ghast`, `nautilus`, `zombie_nautilus`, `sulfur_cube`, `creaking`, `cushion`, `mannequin`), `warden`, `breeze`, `shulker`, `ominous_item_spawner`.
   - Приоритет 2: Display/Interaction-сущности (`block_display`, `item_display`, `text_display`, `interaction`).
   - Приоритет 3: остальные пассивные/нейтральные/враждебные мобы из `entities-ai.md` §8.1–§8.3.

### Фаза 6 — Протокольные расширения, Чат/Подписи, Команды, Плагины и Долги
1. **Безопасность и протокол** (`proto-net.md` §1–§12):
   - Подпись чата (`S_CHAT_SESSION_UPDATE`, `RemoteChatSession`, `LastSeenMessages`, `C_PLAYER_CHAT`, `C_DELETE_CHAT`, `S_CHAT_COMMAND_SIGNED`), спам-троттлинг, `TextFilter`.
   - Cookies, переконфигурация (`C_START_CONFIGURATION` / `S_CONFIGURATION_ACKNOWLEDGED`), Plugin Channels (`custom_payload`), ресурс-паки в Play, `C_CUSTOM_CLICK_ACTION` для диалогов, `ServerLinks`, локализованный `CodeOfConduct`, `LegacyQueryHandler`, `Watchdog`/`CrashReport`, `server.properties` + `eula.txt`, `pause-when-empty-seconds`, JSON-RPC `ManagementServer` (26.3), `Permissions` / `PermissionSet`.
2. **Команды, парсеры, автодополнение и GameTest** (`cmds-data.md` §1–§3, §6–§7):
   - `execute on <relation>`, `advancements=`/`predicate=` в селекторах, `/damage` на мобов с `at`/`by`/`from`, `/enchant` валидация, `/kill` со смертью мобов, `/compute`, `/particle` с параметрами, `/debug function` + `TraceCallbacks`, `/perf`, Tab-complete (`suggest.rs`), `TestBlock`/`TestInstanceBlock`/`/test`.
3. **Плагинный API и архитектурные долги** (`cmds-data.md` §7, §9):
   - Расширение `rine-plugin`, волны 2–4 `ARCH-DEBT.md` (`deslop-please`), остаток `DEBT-002` в `PERF-DEBT.md`, актуализация `PHILOSOPHY.md` §5 и `HANDOFF.md`.

---

## 3. Протокол верификации (как агент отмечает `[x]`)

Перед тем как поменять `- [ ]` на `- [x]` в любом доменном чеклисте, агент **обязан** выполнить все применимые шаги из `AGENTS.md` и `docs/PHILOSOPHY.md`:

1. **Сверка с эталоном Vanilla 26.3**:
   - Найти указанный в пункте класс в `Paper-26.3/paper-server/src/minecraft/java/net/minecraft/`.
   - Прочитать релевантные методы целиком, игнорируя патчи `// Paper`, `// CraftBukkit`, `// Spigot`.
   - Сверить порядок действий, граничные случаи, пакеты, тайминги в тиках и ключи перевода.
2. **Проверка производительности и ограничений горячего пути**:
   - В игровом тике (50 мс): без аллокаций на блок/сущность, без строковых сравнений в циклах, без файлового/сетевого I/O, без `unwrap()`/`panic!()`.
   - Если быстрый алгоритм не найден, задокументировать в `docs/PERF-DEBT.md` с перечнем отвергнутых вариантов.
3. **Автоматические тесты**:
   - Написать unit/integration тест, проверяющий именно сценарий из поля `Проверка:` в чекбоксе.
   - Прогнать `cargo test -p <крейт>` (и при затрагивании нескольких крейтов — `cargo test --workspace`).
4. **Golden-сверка и бот-проверка (где применимо)**:
   - Worldgen / шум: `tools/noise-golden`.
   - Команды / парсеры / дерево команд: `tools/cmdtree` (`golden.py` и `registry_paths_valid`).
   - Сетевое/игровое поведение: `rine-testbot ... --expect-clean` на свободном порту (НЕ 25565!).
5. **Архитектурные ворота (`deslop-please`)**:
   - Прогнать `deslop-please --lang rust --allow .deslop-please.allow` — **0 новых ошибок**.
   - Не прятать новый долг дописыванием `.deslop-please.allow`. При закрытии старого долга — сузить baseline через `--update-allow` и обновить `docs/ARCH-DEBT.md`.
6. **Синхронизация дублирующихся пунктов**:
   - Если закрытый пункт входит в таблицу кросс-доменных пересечений (раздел 5), отметить `[x]` во всех связанных файлах только после проверки всех аспектов этого пункта.

---

## 4. Кросс-доменные слепые зоны (выявлены при верификации)

При сквозной проверке всех 89 пакетов верхнего уровня `Paper-26.3/paper-server/src/minecraft/java/net/minecraft/` и `vanilla-data/generated/reports/` выявлены 4 подсистемы 26.3, не попавшие полностью ни в один из 7 доменов:

- [x] **Таймлайны и атрибуты окружения 26.3 (`world/timeline`, `EnvironmentAttribute`)** [Missing] — в 26.3 реестр `minecraft:timeline` (синхронизируется клиенту) и `EnvironmentAttribute` управляют параметрами окружения во времени (фазы луны, освещённость неба, погода/визуальные/геймплейные атрибуты измерений, привязанные к `WorldClock`, плюс условие лута `environment_attribute_check`). В Rine `timeline` передаётся только как пустой список имён в `SYNCED`, а серверное вычисление `Timeline` / `EnvironmentAttribute` отсутствует. Vanilla: `net.minecraft.world.timeline.*`, `EnvironmentAttribute`, `ServerClockManager` | Rine: `crates/rine-data/src/registry.rs` (только список имён) | Проверка: сверить `world/timeline/` в `Paper-26.3` и проверить `environment_attribute_check` и привязку `timeline` к `world_clock`.
- [x] **Миграция сохранений старых версий (`DataFixers`, `WorldUpgrader`, `FileFixerUpper`)** [Missing] — отсутствует конвейер обновления старых миров (форматы до 26.3 / `DATA_VERSION_26_3`: конвертация имён блоков/предметов/сущностей/NBT/регионов при открытии мира более старой версии). Vanilla: `net.minecraft.util.datafix.*`, `net.minecraft.util.worldupdate.WorldUpgrader`, `net.minecraft.util.filefix.*` | Rine: нет (`crates/rine-world/src/anvil.rs` читает только актуальную схему 26.3) | Проверка: попытка открыть мир версии 1.20/1.21 и сверка конвертации `DataVersion`.
- [x] **Сквозная система `FeatureFlags` (`FeatureFlagSet`, `FeatureFlagRegistry`)** [Missing] — в ванили 26.3 флаги фич (`vanilla`, `trade_rebalance`, `redstone_experiments`, `minecart_improvements`) сквозно фильтруют доступные предметы, блоки, рецепты, сущности, правила игры (`max_minecart_speed`), команды и синхронизацию `C_UPDATE_ENABLED_FEATURES`. В Rine `world/flag` не реализован (везде захардкожен `["minecraft:vanilla"]`). Vanilla: `net.minecraft.world.flag.FeatureFlags`, `FeatureFlagSet` | Rine: `crates/rine-server/src/net.rs` (хардкод) | Проверка: включить экспериментальный пак `minecart_improvements` и проверить доступность `max_minecart_speed` и `NewMinecartBehavior`.
- [x] **Серверная шина уведомлений и Debug/Gizmo-подписки (`server/notifications`, `gizmos`, `util/debug`)** [Missing] — в 26.3 введены `NotificationManager` / `NotificationService` (единые хуки событий для JSON-RPC `ManagementServer` и логов) и система отладочных подписок/гизмо (`DebugSubscriptions`, `Gizmos`, пакеты `C_DEBUG_*` / `S_DEBUG_SUBSCRIPTION_REQUEST`). В Rine отсутствуют. Vanilla: `net.minecraft.server.notifications.*`, `net.minecraft.gizmos.*`, `net.minecraft.util.debug.*` | Rine: нет | Проверка: подписка клиента на `debug/block_value`/`debug_sample` и уведомления `NotificationService`.

---

## 5. Карта кросс-доменных пересечений (дедупликация)

Ряд крупных механик естественным образом затрагивает 2–3 домена (например, сетевой пакет в `proto-net`, игровая логика в `entities-ai`/`player-combat`, данные в `items-inv`). Чтобы избежать двойной работы, ниже указан **владелец реализации** и связанные проекции:

| Подсистема / Механика | Основной домен (владелец) | Связанные проекции в других файлах |
|---|---|---|
| `PoiManager` (`poi/r.*.mca`) | `world-gen.md` §3, §7 | `entities-ai.md` §1 (жители), `cmds-data.md` §1.3 (`/locate poi`) |
| `Raids` / `Raid` / `bad_omen` / `raid_omen` / `hero_of_the_village` | `entities-ai.md` §2 | `world-gen.md` §3 (`raids.dat`), §6 (`raids` rule), `player-combat.md` §4, §9 (боссбар), `items-inv.md` §4.3 |
| `ServerRecipeBook` + `S_PLACE_RECIPE` + `/recipe` | `items-inv.md` §2, §3 | `proto-net.md` §3–§4 (пакеты), `cmds-data.md` §1.3 (`/recipe`), `world-gen.md` §3 (`playerdata`) |
| Транспорт (`S_MOVE_VEHICLE`, `S_PADDLE_BOAT`, `C_MOUNT_SCREEN_OPEN`, сундуки) | `entities-ai.md` §5, §8.5 | `proto-net.md` §3–§4 (пакеты), `player-combat.md` §2, `items-inv.md` §2, `blocks-redstone.md` §1 (`hopper`) |
| `MaceItem` и `Spear` (`KineticWeapon`, `PiercingWeapon`) | `player-combat.md` §3 | `items-inv.md` §1.1, §5 |
| `LootItemCondition` (20) и `LootItemFunction` (42) | `items-inv.md` §4.3 | `cmds-data.md` §5 (`execute if predicate`, `@e[predicate=]`, `/item modify`, `/loot`) |
| `GameEvent` (61 событие, вибрации) | `blocks-redstone.md` §5 | `player-combat.md` §10, `entities-ai.md` §1 (`warden`/`allay`) |
| `TrialSpawner` и `Vault` | `blocks-redstone.md` §1 | `entities-ai.md` §2, `items-inv.md` §4.3 |
| `TheEndGatewayBlockEntity` | `world-gen.md` §7 | `blocks-redstone.md` §1 |
| `command_block_minecart` | `entities-ai.md` §5, §8.5 | `blocks-redstone.md` §5, `cmds-data.md` §3, `proto-net.md` §4 |
| `RandomSequences`, `ScheduledEvents`, `forceload` (`chunks.dat`) | `world-gen.md` §3 | `cmds-data.md` §1.3, §8 |
| `S_CUSTOM_CLICK_ACTION` / `dialog` | `proto-net.md` §2–§4 | `cmds-data.md` §1.3, §6 |
| `Unbreaking`, `Loyalty`, `Channeling`, `Impaling`, `Power`/`Punch`/`Flame`/`Infinity`/`Piercing` | `player-combat.md` §3 | `items-inv.md` §4.1, `entities-ai.md` §6 |
| `TurtleHelmet`, `WolfArmor`, `HorseArmor`, `Harness`, `Leash`, `Bucketable`, `NameTag` | `items-inv.md` §4.4, §5 | `player-combat.md` §4, `entities-ai.md` §4 |
| `FallingBlockEntity` (урон наковальни/сталактита, NBT, Незер/Энд) | `blocks-redstone.md` §2–§3 | `entities-ai.md` §8.7 |
| `ParticleTypes` (параметризованные частицы) | `player-combat.md` §10 | `cmds-data.md` §1.3 (`/particle`), §2 (`parse_particle`) |
| Мульти-измерительные `random_tick` и `containers` | `blocks-redstone.md` §2 | `world-gen.md` §3 |
| `Hardcore` / `difficulty.locked` / `previousGameType` / `LastDeathLocation` | `world-gen.md` §1, §5 | `player-combat.md` §1, `proto-net.md` §3 (`change_difficulty`), `items-inv.md` §5 (`recovery_compass`) |
