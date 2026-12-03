# Rine: состояние проекта и план (для новой сессии)

Обновлено: 2026-12-03.

## Что это

Rine: сервер Minecraft Java 26.3 на Rust. Наблюдаемое поведение совпадает с ванильным 26.3, исполнение оптимизировано под высокую нагрузку (параллельная генерация и трекинг, однократное кодирование пакетов на всех зрителей, батчи обновлений по секциям, I/O вне тика). Клиент 26.3 подключается и играет. Основная ветка `master`.

## Крейты

- `rine-protocol`: сетевые кодеки, криптография (RSA-1024, AES-128/CFB8, подписанный чат `C_PLAYER_CHAT`), NBT (`NbtAccounter` 512 / 2 МиБ, `NbtIo` gzip, побитовое сохранение порядка ключей Java `HashMap`), фреймы, id пакетов, текстовые компоненты (`Text`), `SlotDisplay`/`RecipeDisplay`.
- `rine-data`: таблицы блоков, предметов, сущностей, реестров (`32` синхронизируемых реестра 26.3), тегов, чар (`enchantments.json`), рецептов и лут-таблиц (`all_loot_tables.json.z`) из jar 26.3.
- `rine-command`: парсер Brigadier и всех 62 типов аргументов 26.3 (`assets/tree.json`), валидаторы кодеков компонентов предметов/текста/частиц/inline `ResourceOrId`, динамические реестры и теги датапаков, серверный автодополнитель (`suggest.rs`), opt-in integrated/dev/plugin ветки дерева.
- `rine-plugin`: асинхронный JVM-мост (`PluginHost`) с `plugin-api` (`org.bukkit.*` + `rine.api`), 21 событий, 12 синхронных хуков, 18 действий (`Action`), 7 синхронных запросов мира (`Query`), планировщик задач (`PluginScheduler`), права (`PermissionStore`), конфиги (`PluginConfig`), горячая перезагрузка.
- `rine-world`: чанки, Anvil-хранилище (`region`, `entities`, `poi`), инкрементальный и фоновый свет (`LevelLightEngine`), измерения Overworld/Nether/End, пресеты мира (`default`, `flat`, `large_biomes`, `amplified`, `single_biome_surface`), `ProtoChunk`, `WorldBorder`, `PoiManager`, `DistanceManager`, `EnvironmentAttributes` и `Timeline`.
- `rine-worldgen`: побитовый порт ванильной генерации 26.3 (`Overworld`, `Nether`, `End`, 5 пресетов, карверы, фичи, структуры + `Jigsaw`/`Beardifier`, смешивание старых чанков `Blender`) со сверкой против jar (`tools/noise-golden`). Планировщик `Pipeline` подключён к серверу (`vanilla_vegetation = true` по умолчанию) с инкрементальным фоновым сбросом кромки декорации (`DEBT-002`).
- `rine-server`: игровой цикл (50 мс тик), сеть (Login/Configuration/Play, Mojang `hasJoined`, Velocity/BungeeCord, JSON-RPC Management Server, Query, RCON, `DebugSubscriptions`), блоки и редстоун (поршни, рельсы, наблюдатели, спавнеры, Trial Spawner, Vault, Sculk Catalyst, падающие блоки, жидкости, огонь, котлы, наковальня, проигрыватель, взрывы и wind charge), инвентарь и контейнеры (верстак, печи, варочная стойка, стол зачарования, точило, маяк, торговля, книга рецептов `ServerRecipeBook`, компоненты предметов и лут-таблицы), все 161 сущностей и мобов (ИИ, `MobBehavior`, цели, поиск пути, верховая езда, боссы, рейды, мобы 26.3, персистентность сущностей в чанках и данных игроков `playerdata/<uuid>.dat`), команды 26.3 (включая `/compute`, `/item`, `/loot`, `/recipe`, `/test` GameTest, `/jfr`, `/dialog`, `command_block_minecart`), фоновый загрузчик `.zip`/папок датапаков, 8 `RELOADABLE_REGISTRIES`, 51 `WORLD_REGISTRIES` + `dimension`, 34 реестра тегов и `C_UPDATE_TAGS` при `/reload`.
- `rine-testbot`: боты со строгой проверкой протокола (`--expect-clean`).

## Запуск и проверка

- Сервер: `cargo build --release -p rine-server`, затем запуск бинарника `rine` (порт `25565` занят живым сервером владельца — тестовые запуски агентов только на других портах, например `25570`).
- Юнит- и интеграционные тесты: `cargo test --workspace`.
- Архитектурный аудит: `deslop-please --lang rust --allow .deslop-please.allow`.
- Боты: `cargo run --release -p rine-testbot -- 127.0.0.1:25570 --bots 2 --seconds 10 --expect-clean`.
- Бенч TNT: `cargo test --release -p rine-server bench_tnt -- --ignored --nocapture`.
- Ванильный эталон для сверок: `vanilla-data/` (jar 26.3, порт `25566`).

## Отслеживание паритета и долгов

- Детальный аудит паритета 26.3 по доменам: `docs/audit/gap-26.3/` (`VANILLA-26.3-CHECKLIST.md`, `proto-net.md`, `world-gen.md`, `blocks-redstone.md`, `entities-ai.md`, `items-inv.md`, `player-combat.md`, `cmds-data.md`).
- Архитектурный долг (`deslop-please`, волны рефакторинга): [docs/ARCH-DEBT.md](ARCH-DEBT.md).
- Долги производительности: [docs/PERF-DEBT.md](PERF-DEBT.md).
- Философия и отступления от ванилы: [docs/PHILOSOPHY.md](PHILOSOPHY.md).

## Правила работы

- Порт только из исходников `Paper-26.3/paper-server/src/minecraft/java/net/minecraft/` (метки `// Paper` / `// CraftBukkit` / `// Spigot` не ваниль; при сомнениях сверять байткод через `javap`).
- Каждая часть генерации сверяется с ванилью (`tools/noise-golden`), цель — 0 расхождений.
- Порт `25565` занят живым сервером владельца; тесты и боты только на других портах.
- Любой новый код обязан проходить `cargo test --workspace` и `deslop-please --lang rust --allow .deslop-please.allow` с 0 новых ошибок.
