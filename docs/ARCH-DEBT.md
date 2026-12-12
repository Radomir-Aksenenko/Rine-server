# Архитектурный долг (`deslop-please`)

Реестр структурного долга workspace `Rine-server`, отслеживаемого линтером [`deslop-please`](https://github.com/deterministic-machines/deslop-please) (принцип *глубоких модулей и узких интерфейсов*, см. [PHILOSOPHY.md](PHILOSOPHY.md)).

## Команды проверки

```bash
# Обязательная проверка перед коммитом (0 новых ошибок):
deslop-please --lang rust --allow .deslop-please.allow

# Полный аудит без suppress-списка:
deslop-please --lang rust

# Проверка одного крейта или модуля:
deslop-please --lang rust rine-server

# Сужение baseline после закрытия существующего долга:
deslop-please --lang rust --update-allow .deslop-please.allow
```

## Приоритет законов

1. **Ванильный паритет 26.3 и точный ванильный порядок выполнения** в сложных системах (редстоун, фазы тика, события, блоки, генерация/декорация).
2. **Скорость под капотом** (плоские структуры данных, LUT, SoA, zero-alloc горячие пути, параллельность с детерминированным слиянием, I/O вне тика).
3. **Глубокие модули и узкие интерфейсы** — строятся бесплатными абстракциями (`#[inline]`, статическая диспетчеризация `<T: Trait>`, владение данными на правильном слое) и не имеют права нарушать пункты 1 и 2.

Если какой-то элемент из `.deslop-please.allow` нельзя переделать без ущерба для паритета, ванильного порядка выполнения или производительности, он помечается в этом документе как осознанное исключение с обоснованием.

## История сокращения долга

| Волна | Дата | Всего | `module-cycle` | `tangle` | `field-leak` | `shallow-module` | `wide-directory` | `long-file` |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| Базовый срез | 2026-11-29 | 105 | 9 | 7 | 74 | 6 | 4 | 5 |
| Волна 1 (ядро) | 2026-11-29 | **76** (-29) | **5** (-4) | **4** (-3) | **52** (-22) | 6 | 4 | 5 |
| Волна 1.5 (26.3 паритет) | 2026-12-03 | **71** (-5) | 5 | **3** (-1) | **50** (-2) | 6 | **3** (-1) | **4** (-1) |
| Фаза 0.2 (стабилизация CI) | 2026-12-06 | **71** (0 новых) | 5 (24 модуля) | 3 (1657 эл.) | 50 | 6 | 3 | 4 |
| Фаза 3.3 (Волна 2.1 redstone) | 2026-12-06 | **69** (-2) | **4** (-1) | 3 (1656 эл.) | 50 | 6 | 3 | **3** (-1) |
| Волна 2.2 (`cmd` слои) | 2026-12-11 | **69** (6 -> 2 мод. в `cmd`) | 4 | 3 (1656 эл.) | 50 | 6 | 3 | 3 |
| Волна 2.3 (`place`, `durability`, `plugins`, `cmd`) | 2026-12-12 | **69** (115 -> 113 мод. в `Game` tangle) | 4 | 3 (**1651** эл., -5) | 50 | 6 | 3 | 3 |

### Волна 1 (2026-11-29): базовые слои и чистые границы (-29 диагностик)

Закрытые циклы и tangle (схемы «до и после»):

1. **`rine-command`: `error <-> reader` (`module-cycle` + `tangle` на 17 элементов)**
   ```text
   ДО:     error ──(Reader, cursor, input_arc)──▶ reader ──(CmdResult, builtin::*)──▶ error
   ПОСЛЕ:  reader ──(impl ErrorContext, CmdResult, builtin::*)──▶ error (trait ErrorContext)
   ```
   Инверсия зависимости через zero-cost трейт `ErrorContext`: модуль ошибок больше не знает о состоянии лексера.

2. **`rine-server`: `net <-> game` (`module-cycle` + `tangle` `NewPlayer/PlayerData/Player`)**
   ```text
   ДО:     net ──(game::playerdata::{PlayerData, read})──▶ game ──(NewPlayer, Out, Shared)──▶ net
           NewPlayer ──▶ PlayerData::capture ──▶ Player::new ──▶ NewPlayer
   ПОСЛЕ:  net ──▶ crate::playerdata (чистое хранилище) ◀── game::playerdata ◀── game ──▶ net
   ```
   Слой персистентности вынесен на верхний уровень (`crates/rine-server/src/playerdata.rs`) рядом с `config`, `out`, `stack`; `game::playerdata` стал тонким адаптером `capture`/`apply`.

3. **`rine-server::game::blocks`: 6-модульный цикл (`bed, cauldron, interact, signs, tools, uses`)**
   ```text
   ДО:     interact (типы + диспетчер) ◀──▶ {bed, cauldron, signs, tools, uses}
   ПОСЛЕ:  interact (диспетчер) ──▶ {bed, cauldron, signs, tools, uses} ──▶ blocks (UseCtx, Res, UseOut, ItemOp)
   ```
   Общие типы протокола взаимодействия перенесены в родительский модуль `blocks`, `interact` остался чистым диспетчером.

4. **`rine-server::game`: `World <-> blockinv` (`tangle` на 4 элемента)**
   ```text
   ДО:     World::{unload_idle, save_chunks} ──▶ blockinv::{chunk_unloading, flush_all} ──▶ World::chunks
   ПОСЛЕ:  World (impl ChunkAccess) ──▶ blockinv::{chunk_unloading, flush_all}<W: ChunkAccess>
   ```
   Статическая диспетчеризация по узкому трейту `ChunkAccess` без аллокаций и без обратной связи `blockinv -> World`.

5. **`rine-worldgen::feature`: 4-модульный цикл (`column, placement, predicate, state_provider`)**
   ```text
   ДО:     column ──▶ state_provider ──▶ predicate ──(direction_of)──▶ column
   ПОСЛЕ:  {column, predicate, feature::mod} ──▶ shape::{DIRECTIONS, direction_of}
   ```
   Разбор направлений `direction_of` перенесён в `shape.rs` рядом с константой `DIRECTIONS`.

6. **Инкапсуляция `field-leak` из первых принципов (-22 утечки):**
   - `rine-world` (**0 ошибок в крейте**): `last_touch: AtomicU64` перенесён из `RegionFile` / `AnvilRegionFile` в кэш-обёртки пула `CachedRegion` / `CachedAnvilRegion` (бонус: lock-free LRU eviction вместо `try_lock`), инкапсулированы `file`, `offsets`, `entries`, `Noises::{cheese, tun_a, tun_b}`.
   - `rine-testbot` (**0 ошибок в крейте**): `session` стал методом `Bot::run_session`, инкапсулированы `bytes_rx`, `dec`, `next_cmd_at`, `state`.
   - `rine-protocol` (**0 `field-leak`**): `CompressScratch::finish_compressed`, `FrameDecoder::set_compression`.
   - `rine-server`: `Loot::{drops_into, destroy_progress}`, `TimerQueue::pop_due`, `PlayerIndex::{nearest_tempting, raycast_player}`, `Game::run_with_console`.

## Оставшийся baseline (71 запись в `.deslop-please.allow`) и план следующих волн

### Закрыто в волне 1.5 (2026-12-03, -5 диагностик)

- **`tangle` в `rine_command::args::component`**: 9 взаимно рекурсивных функций сведены в единый структурный валидатор без цикла.
- **`field-leak` `PathScratch::nodes`** (`rine_server::game::entity::ai::pathfind`) и **`Region::effects`** (`rine_worldgen::feature::region`): инкапсулированы узкими методами владельцев.
- **`wide-directory` `crates/rine-server/src/game/cmd/commands/`**: 27 плоских файлов разнесены в ациклический DAG из 9 подмодулей (`core/`, `entity_ops/`, `flow/`, `item_ops/`, `misc/`, `players/`, `scoreboard/`).
- **`long-file` `cmd/commands/scoreboard.rs`**: разделён на `scoreboard/{mod.rs,persist.rs,handlers.rs}` (`<= 1415` строк каждый).
- **Дополнительные чистки (`rine-server`)**: устранён `shallow-module` в `components::stats` (`PlayerStats::reset` скрыт), из цикла `rine_server::game` выведены `ai::fluid`, `projectile` и `handle`.

### Фаза 0.2 (2026-12-06): удержание границ `rine_server::game` (0 новых ошибок)

Устранён регрессионный рост цикла `rine_server::game` (25 -> 24 модуля) и `tangle` `Game` (1660 -> 1657 элементов, строже baseline 1658):

1. **`rine_server::game`: `plugins <-> handle` (инверсия `InjectInboundPacket`)**
   ```text
   ДО:     plugins ──(handle::handle_raw)──▶ handle ──(plugins::intercept_inbound(&Game))──▶ plugins
   ПОСЛЕ:  plugins ──(Player::push_injected_inbound)──▶ player ◀── handle::process_inbound
           handle  ──(plugins::intercept_inbound(Option<&PluginHost>, &str, &[u8]))──▶ plugins
   ```
   Вместо прямого обратного вызова `plugins -> handle::handle_raw` синтетические входящие пакеты складываются в `Player::injected_inbound` (`VecDeque<BytesMut>`, нулевые аллокации при пустой очереди) и разбираются в `handle::process_inbound` в том же тике. `plugins::{intercept_inbound, resend_chunk_to_viewers, sync_snapshot_parts}` переведены с `&Game`/`&mut Game` на узкие заимствования полей.
2. **`crates/rine-server/src/game/mod.rs` (`long-file` 2007 -> 1980 строк)**: удалены 5 неиспользуемых методов (`save_ops`, `export_maps_to_store`, `send_chunk_viewers_except`, `broadcast_chat`, `spawn_placed_entity`).
3. Baseline `.deslop-please.allow` сужен командой `deslop-please --lang rust --update-allow .deslop-please.allow` (tangle `Game`: 1658 -> 1657).

### Волна 2: локальные циклы без затрагивания `Game`-оркестратора

- **`module-cycle` в `rine_server::game::redstone` (`engine, piston, rails`) + `long-file` `redstone/engine.rs` — ЗАКРЫТО (2026-12-06)**:
  ```text
  ДО:     engine (Lvl, Rs, сигналы + диспетчер) ◀──▶ {piston, rails}
  ПОСЛЕ:  engine (диспетчер + Engine: EngineOps) ──▶ {piston, rails} ──▶ core (Lvl, Rs, сигналы, EngineOps)
          engine ───────────────────────────────────────────────────────▶ core
  ```
  Базовые типы (`Lvl`, `Rs`, `fl`, `prio`, `Moving`, `Scratch`, сигналы, очереди тиков/обновлений) и zero-cost статический трейт `EngineOps` вынесены в нижний слой `redstone::core`; `piston` и `rails` параметризованы по `E: EngineOps` (нулевой оверхед, точный ванильный порядок `CollectingNeighborUpdater` и `LevelTicks`). Одновременно `redstone/engine.rs` сократился с 3122 до 1979 строк (ниже порога 2000), `Game` tangle сузился с 1657 до 1656 элементов, `.deslop-please.allow` сужен (-2 записи).
- **`module-cycle` в `rine_server::game::cmd` (`cmdblock, commands, exec, feedback, select, source`) — ЧАСТИЧНО ЗАКРЫТО (2026-12-11, 6 -> 2 модуля)**:
  ```text
  ДО:     {cmdblock, commands, exec, feedback, select, source} (6-модульный цикл)
  ПОСЛЕ:  source ◀── cmdblock ◀── feedback ◀── exec ◀── {commands ◀──▶ select}
  ```
  `Callback`, `text_from_tag` и форматирование имён (`player_display_name`, `entity_names`, `display_name`) перенесены на базовый слой `cmd::source`; состояние `cmdblock::State` вынесено из `commands::States` в `Game::cmdblock`. Из цикла выведены 4 модуля (`source`, `cmdblock`, `feedback`, `exec`), а чтения состояния из `select` инвертированы через zero-cost статический трейт `SelectQuery`. `.deslop-please.allow` сужен (`--update-allow`).
- **Волна 2.3 (2026-12-12): инверсия `durability`, `place`, `cmd` и углубление `plugins` (`Game` tangle 1656 -> 1651, 115 -> 113 модулей)**:
  ```text
  ДО:     {durability, place} ◀──(Game, entity, redstone, track, blocks, fluids, world)──▶ Game
          plugins::{post, check, tab_complete}(&Game) ◀──▶ Game
  ПОСЛЕ:  track (impl DurabilityHost, PlaceWorld, PlaceHost for Game) ──▶ {durability, place} (чистые leaf-слои)
          {handle, interact, cmd, mod} ──(Option<&PluginHost>)──▶ plugins::emit (без зависимости от Game)
  ```
  - `durability` и `place` переведены на zero-cost статические трейты `DurabilityHost`, `PlaceWorld`, `PlaceHost` (`#[inline]`), полностью выведены из `Game` tangle (-2 модуля в SCC: 115 -> 113); удалён глобальный callback `BE_LOOKUP` в `cmd::commands::misc::compute` в пользу `SelectQuery::sq_block_entity_nbt_in`.
  - `plugins` углублён выделением `plugins/emit.rs` (чистый leaf-слой на `Option<&PluginHost>` для `post`, `check`, `tab_complete` и всех `emit_*`) и узких доменных обработчиков действий без `&mut Game`; хелперы мульти-измерений в `cmd` переведены с `&Game` на `&World`/`&mut World`, а синхронизация кастомных рецептов перенесена в `RecipeState`. Baseline `.deslop-please.allow` сужен (`--update-allow`).

### Волна 3: `rine-worldgen` (циклы, tangle и утечки `Region`/`VegTable`)

- **`module-cycle` в `rine_worldgen` (`carver, feature, overworld`)** и `tangle` (20 элементов):
  - `overworld` вызывает `feature::prime_proto_heights_col_major` и `carver::apply_carvers`, которые тянут `Overworld`.
  - План: отделить данные конфигурации мира (`OverworldSpec` / `Heightmap`) от оркестратора стадий `Overworld::generate_stages_inner`.
- **`module-cycle` в `rine_worldgen::feature` (`block_entity, heightmap, moss_carpet, region, vegetation`)** и `tangle` (70 элементов):
  - `region` содержит `Pos`/`Tags`/`Region`, а также ссылается вверх на `VegTable`, `BlockEntity`, `heightmap`.
  - План: выделить базовые примитивы (`Pos`, `Tags`) отдельно от `Region`, а `Region::tags` / `Region::run_*` инкапсулировать методами.
- **`wide-directory`**: `crates/rine-worldgen/src/feature/` (44 файла) — сгруппировать по категориям фич (`ore/`, `cave/`, `surface/`, `veg/`).
- **`long-file`**: `density/tree.rs` (3912 строк), `noise.rs` (2337 строк) — разделить по логическим блокам без потери SIMD/inlining и с нулевыми расхождениями golden-тестов.

### Волна 4: ядро `rine-server::game` (`Game`, `World`, `blocks/`, `commands/`)

- **`module-cycle` (19 модулей в `rine_server::game`)** и **`tangle` на `Game` (1198 элементов)**:
  - Корневая причина: `Game` — монолитный контейнер состояния, который передаётся целиком (`&mut Game`) в каждую подсистему, а сам `Game::do_tick` вызывает эти же подсистемы.
  - План: постепенно переводить подсистемы с `&mut Game` на узкие контексты/срезы нужных подструктур (как сделано с `ChunkAccess` для `blockinv`), **строго сохраняя порядок фаз в `Game::do_tick`**.
- **`World` `field-leak` (13 полей: `chunks`, `redstone`, `rs_*`, `fluids`, `touched`, `be_*`, `generator`, `wake`)**:
  - Подсистемы редстоуна, жидкостей и контейнеров напрямую мутируют поля `World`.
  - План: дать `World` узкие предметные методы для каждого протокола (с `#[inline]`, без накладных расходов).
- **`wide-directory`**:
  - `crates/rine-server/src/game/` (29 файлов)
  - `crates/rine-server/src/game/blocks/` (29 файлов)
- **`long-file`**:
  - `redstone/engine.rs` (2338 строк)
  - `containers.rs` (2182 строки)

### Осознанные исключения (пересмотрены и утверждены, `shallow-module` и data-таблицы)

По итогам ревью (приоритет законов из [PHILOSOPHY.md](PHILOSOPHY.md): ванильный паритет 26.3 и нулевые накладные расходы в горячем пути выше формальных метрик линтера) следующие записи в `.deslop-please.allow` **формально утверждены как постоянные осознанные исключения**:
- `rine_data` (`Blocks`, `Items`, `EntityTypes`, `Registries`, `Registry`, `shallow-module` `rine_data` и `rine_data::blocks`): статические таблицы из `vanilla-data` с прямым O(1)-доступом без обёрточных накладных расходов.
- `rine_protocol` (`shallow-module` `rine_protocol` и `rine_protocol::nbt`) и `rine_command::error` (`shallow-module`): библиотека примитивов протокола 777 и ошибок Brigadier с большим числом публичных конструкторов по спецификации 26.3.
- `rine_server::game::redstone::data` (`shallow-module`): статическая таблица свойств редстоун-блоков для горячего пути тика.
