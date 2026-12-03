# Перенос ванильных команд: руководство для исполнителей

Цель: каждая команда со стороны игрока выглядит и ведёт себя как в ванильном
26.3 (те же ошибки, те же сообщения, те же коды результата), а внутри
работает быстро. Источник истины: исходники
`Paper-26.3/paper-server/src/minecraft/java/net/minecraft/`. Всё, что помечено
`// Paper` / `// CraftBukkit` / `// Spigot`, это не ваниль: берите ванильное
поведение (если неясно, какое оно, опишите это в отчёте).

## Где что лежит

- `crates/rine-command` (не зависит от игры):
  - `assets/tree.json`: дерево команд, снятое с ванильного сервера на уровнях
    прав 0-4. Узел знает путь (`"gamemode gamemode target"`), тип аргумента,
    уровень. Грамматику руками не пишем.
  - `reader.rs`: `Reader`, копия Brigadier `StringReader` (те же ошибки).
    Курсор в байтах. `read_int/read_float/read_double/read_long/read_boolean`,
    `read_string` (кавычки), `read_unquoted_string`, `read_quoted_string`,
    `expect(c)`, `peek()`, `skip()`, `can_read()`, `can_read_n(n)`,
    `skip_whitespace()`, `remaining()`, `cursor` (pub).
    `Reader::is_allowed_in_unquoted_string(c)` = `[0-9A-Za-z_.+-]`.
  - `error.rs`: `CmdError { msg: Text, input, cursor }`.
    `CmdError::at(Text, &reader)` = Brigadier `createWithContext(reader)`,
    `CmdError::new(Text)` / `CmdError::key("k")` / `CmdError::tr("k", args)` =
    `create()`. `builtin::*` = стандартные ошибки Brigadier.
    `lit(v)` делает аргумент перевода из числа/строки (`translatableEscape`).
    `java_double(f64)`, `java_float(f32)` печатают числа как Java.
  - `args/mod.rs`: `ArgType` (62 парсера), `ParseEnv` (права и динамические реестры датапаков) и `Arg` (значения). Значения не
    зависят от источника: селекторы и координаты разрешаются при исполнении.
  - `args/*.rs`: парсеры с валидацией кодеков (компоненты предметов, текстовые компоненты, частицы, inline `ResourceOrId`).
  - `suggest.rs`: серверный автодополнитель (селекторы, свойства блоков, компоненты предметов, NBT-пути, теги, провайдеры).
  - `lang.rs`: английские строки (`lang::plain(&Text)` = `getString()`).
- `crates/rine-protocol/src/text.rs`: `Text` (как ванильный `Component`):
  `Text::plain(s)`, `Text::key("k")`, `Text::tr("k", vec![args])`,
  `.color("red")`, `.bold()`, `.italic()`, `.underlined()`, `.push(child)`,
  `.on_click(click_suggest(..))`, `.on_hover(hover_text(&t))`, `.insertion()`.
  Сообщения игроку всегда `Text::tr` с ванильным ключом, не готовая строка.
- `crates/rine-server/src/game/cmd/`:
  - `mod.rs`: `Commands` (реестр исполнителей, 10-корзинный кэш разбора по `(level, selectors_allowed)`, opt-in integrated/dev/plugin команды), `Ctx` (контекст исполнителя),
    `perform(g, src, line)`, `report_parse_error`, `EntMeta`.
  - `exec.rs`: очередь исполнения (порт `ExecutionContext`), `Callback`,
    `Frame`, `Mods`, `Function`, `TraceCallbacks`, `queue_command`, `queue_function`.
  - `source.rs`: `Source` (= `CommandSourceStack`), `Output`.
  - `feedback.rs`: `send_success`, `send_failure`, `send_system`,
    `display_name(g, eid)`, `player_display_name(g, slot)`,
    `entity_type_id(g, eid)`, `item_description_id(item)`.
  - `select.rs`: селекторы (включая `advancements=`, `predicate=`, per-world RNG) и разрешение текста: `find_entities`,
    `find_players`, `entity_pos`, `entity_rot`, `scoreboard_name`,
    `plain_name`, `text_from_tag`, `resolve_text`, `join_names`.
  - `packs.rs` и `datapack_store.rs`: фоновая загрузка папок и `.zip`-датапаков, валидация `pack.mcmeta` (`min_format`/`max_format`/`overlays`/`filter`/`features`), 8 `RELOADABLE_REGISTRIES`, 51 `WORLD_REGISTRIES` + `dimension`, 34 реестра тегов и `C_UPDATE_TAGS` в Play.
  - `cmdblock.rs`: командные блоки и `command_block_minecart`.
  - `suggest_bridge.rs`: сбор живого `SuggestEnv` для `S_COMMAND_SUGGESTION`.
  - `rules.rs`: игровые правила, `g.rules.bool("send_command_feedback")`,
    `g.rules.int("max_block_modifications")`.
  - `commands/`: исполнители сгруппированы по доменам (`core/`, `entity_ops/`, `flow/`, `item_ops/`, `misc/`, `players/`, `scoreboard/`, `world.rs`, `mod.rs`).

## Как пишется исполнитель

```rust
pub fn register(c: &mut Commands) {
    // путь = имена узлов от корня через пробел, как в tree.json
    c.exec("gamemode gamemode", |x| { ... Ok(count) });
    c.exec("gamemode gamemode target", other_fn);
}

fn other_fn(x: &mut Ctx) -> CmdResult<i32> {
    let mode = x.enum_("gamemode");          // имя аргумента = имя узла
    let targets = x.players("target")?;      // ошибки селектора как в ванили
    x.success(Text::tr("commands.x.success", vec![x.player_name(slot)]), true);
    Err(CmdError::key("commands.x.failed"))  // ошибка: красное сообщение
}
```

- Возвращаемое число = результат команды (для `execute store`).
- `Err(CmdError)` = ванильный `throw ...Exception.create()`. Красный цвет и
  вывод делает очередь, сами не отправляйте.
- `x.success(text, broadcast)` = `source.sendSuccess(() -> text, broadcast)`.
- `register` модуля вызывается из `commands/mod.rs::register_all`.
- Пути проверяются при старте: опечатка в пути роняет запуск (это нарочно).
- Литерал на позиции i в текущей стадии: `x.lit(i)` (0 = имя команды).
- Наличие необязательного аргумента: `x.has("name")`.

### Геттеры `Ctx`

| Тип аргумента в tree.json | Геттер |
|---|---|
| brigadier:integer / long / float / double / bool | `x.int(n)`, `x.long(n)`, `x.float(n)`, `x.double(n)`, `x.bool(n)` |
| brigadier:string, objective, team, objective_criteria | `x.str(n)` |
| resource_location, dimension, resource, resource_key | `x.id(n)` (`namespace:path`) |
| gamemode, entity_anchor, heightmap, template_* , swing_animation | `x.enum_(n)` |
| entity | `x.entities(n)?` (eid, ошибка если пусто), `x.optional_entities(n)?`, `x.entity(n)?`, `x.players(n)?` (слоты), `x.optional_players(n)?`, `x.player(n)?` |
| game_profile | `x.profiles(n)?` → `Vec<(String, Uuid)>` |
| vec3 / vec2 / rotation | `x.vec3(n)` `[f64;3]`, `x.vec2(n)`, `x.rotation(n)` `[xRot, yRot]`, `x.coords(n)` (сырые, `.is_relative(axis)`) |
| block_pos | `x.block_pos(n)?` (загружен и в мире), `x.block_pos_unchecked(n)`, `x.spawnable_pos(n)?` |
| column_pos | `x.column_pos(n)` |
| component | `x.component(n)?` (разрешённый `Text`) |
| message | `x.message(n)?` |
| nbt_tag / nbt_compound_tag / style | `x.nbt(n)` (`&Tag`) |
| остальное | `x.arg(n)` и `match` по `Arg` |

Источник: `x.src` (`pos`, `rot`, `level`, `entity`, `text_name`, `display`,
`silent`). `x.source_player()?` = `getPlayerOrException`,
`x.source_entity()?` = `getEntityOrException`. `x.pose()` для координат.

### Состояние игры (`x.g: &mut Game`)

- Игроки: `g.players: Vec<Option<Player>>` по слотам, `g.player(slot)`,
  `g.find_player(name)`, `g.by_eid: eid → слот`. В `Player`: `name`, `uuid`,
  `eid`, `pos`, `yaw`, `pitch`, `gamemode`, `health`, `food`, `inv`,
  `p.msg(&text)`, `p.send(packet)`, `p.teleport(x, y, z, yaw, pitch)`.
- Сущности: `g.entities.get(eid)`, `g.entities.list` (`Ent`: `eid`, `uuid`, `dim`,
  `kind` = `Mob`/`Item`/`Tnt`/`Falling`/`Projectile`/`Boat`/`Minecart`/`Other`, `pos`, `vel`, `removed`). Спавн:
  `entity::spawn_*` / `commands::entity_ops::summon`. Урон/смерть мобов маршрутизируются через `entity::ai::systems::effects::hurt_mob_by_idx` (а не прямое выставление `removed = true`).
- Метаданные для команд (теги, имя, ...): `g.ent_meta: HashMap<eid, EntMeta>`.
- Мир (мульти-измерения): используйте `g.dim_world(x.src.dim_id())` / `g.dim_world_mut(x.src.dim_id())` (вместо прямого `g.world`, который относится только к Overworld):
  `w.get_block(x, y, z) -> u16`, `w.set_block(BlockPos::new(x, y, z), state) -> old` (изменения уходят клиентам пачкой по секциям), `w.is_loaded(x, z)`.
  Блоки: `rine_data::get().blocks` (`parse_state`, `default_state`,
  `block_of(state).name`, `get_prop`, `with_prop`).
- Время: `g.day_time`, `g.tick`. Спавн: `g.spawn`.
- Пакеты: `crate::out::*` (`system_chat`, `game_event`, `sound`, ...).
  Нового пакета нет: формат берите из
  `net/minecraft/network/protocol/game/Clientbound*.java`, id из
  `rine_protocol::ids::play::C_*` (сверено с `vanilla-data/generated/reports/packets.json`).
- Широковещательно: `g.broadcast.push(out::frame(pkt))`.


### Дополнения (волна 2)

- Состояние подсистемы: структура `State` в своём модуле, лежит в
  `g.cs.<модуль>` (`g.cs.scoreboard`, `g.cs.world`, `g.cs.effect`,
  `g.cs.bossbar`, `g.cs.stopwatch`, `g.cs.storage`, `g.cs.datapack`,
  `g.cs.gametest`, `g.cs.profiling`, `g.cs.recipes`, `g.cs.dialog`, `g.cs.dev`).
  Не храните состояние команд в глобальных `static Mutex` или `thread_local!`.
- Узлы дерева с одинаковым содержимым общие (так их шлёт ванильный пакет):
  у такого узла один путь в `tree.json`, и исполнитель вешается на этот
  путь. Какая ветка была выбрана, узнавайте по литералам стадии `x.lit(i)`.
  Список всех путей команды:
  `python -c "import json;[print(n['path']) for n in json.load(open('crates/rine-command/assets/tree.json')) if n['exec'] and n['path'].split()[0]=='ИМЯ']"`.
- После редиректа (`execute ... run`) у стадии нет литерала `execute`, но
  у обычных команд `x.lit(0)` всегда имя команды.
- Покрытие: `cargo test -p rine-server --bin rine registry_paths_valid -- --nocapture`
  проверяет, что все пути `tree.json` имеют исполнители.
- Живые сущности и мобы: команды атрибутов, эффектов, урона, зачарований, экипировки, `/ride` и `execute on` поддерживают как игроков, так и живых мобов (`Kind::Mob`); для неживых сущностей возвращайте ванильную ошибку (`...failed.entity` / пропуск цели).
- Пакеты клиенту: используйте готовые конструкторы в `crates/rine-server/src/out.rs`, id из `rine_protocol::ids::play`.

## Правила

1. Портировать с исходников, не по памяти. Ключи переводов, порядок
   аргументов перевода, коды возврата и условия ошибок как в Java.
2. Сообщение `sendSuccess(..., true)` идёт админам через `x.success(t, true)`.
3. Не паниковать в исполнителях (сервер собран с `panic = "abort"`): возвращайте `CmdError`.
4. Горячие пути без синхронного I/O, лишних аллокаций и строковых сравнений в циклах; массовые
   изменения блоков через `w.set_block` (они пакуются по секциям).
5. Комментарии в коде на английском, коротко. Документы и тексты для игроков на русском.
6. Проверка: `cargo test -p rine-command -p rine-plugin -p rine-server`,
   `deslop-please --lang rust --allow .deslop-please.allow`.
   Порт 25565 занят, тестовый сервер только на других портах.
7. Коммит: `feat(commands): ...` по-английски с `Co-Authored-By`, только свои файлы.
