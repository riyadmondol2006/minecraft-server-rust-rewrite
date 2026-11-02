# Gameplay architecture (mc-server)

How mcrs simulates the world: entities, blocks, block entities, items, menus, players and
dimensions, in vanilla 26.3 order. This is the map for the three gameplay agents:

- **Agent A** — entities, mob AI, physics, combat, player movement.
- **Agent B** — blocks, redstone, fluids, block entities.
- **Agent C** — inventories, crafting, recipes, loot, commands, advancements.

Read `docs/ARCHITECTURE.md` and `AGENTS.md` first. The decompiled 26.3 sources in `reference/`
are the spec; every module cites the vanilla class/method it ports. Status, verification and
known gaps are in `docs/STATUS.md` → "Gameplay core".

## 1. Principles

1. **One authoritative tick thread.** All gameplay state (`Game`, its `Level`s, `Player`s) is
   owned by the game thread (`game::Game::run`). Nothing gameplay-related is shared with tokio or
   rayon tasks except immutable snapshots (chunk data for encoding/saving).
2. **`Ctx` is the world as gameplay code sees it** (`game/ctx.rs`): one dimension (`level`), all
   players, world state (rules, time, weather), shared data, the entity-id counter, the tick
   counter and a `Deferred` queue. Vanilla code that receives a `Level`/`ServerLevel` maps to code
   that receives `&mut Ctx`. Build one with `Game::ctx(li)`.
3. **Behaviour by vanilla class.** Blocks and items carry their vanilla Java class chain (dumped
   from the jar into `block/classes.rs`). A behaviour bound to a class applies to every block
   whose chain contains it, unless a more specific class is bound — exactly like Java
   inheritance. `registry::is_instance(block, "FallingBlock")` is `instanceof`.
4. **Nothing is lost.** Entities, block entities, items and scheduled ticks keep every NBT key
   mcrs does not model (`raw` compounds, `UnknownEntity`, `GenericBlockEntity`, opaque component
   values) and write them back unchanged.
5. **Vanilla quirks are reproduced** and marked (`vanilla quirk:` comments): e.g. the `yDist3`
   bug in "moved wrongly", `Inventory.add` returning false after a partial add, the decrement
   without clamping in `ContainerOpenersCounter`.

## 2. Module map

| Module | Vanilla | Owner |
|---|---|---|
| `game/mod.rs` | `MinecraftServer` loop, `PlayerList` join/leave, chunk tracking | architect |
| `game/tick.rs` | `tickChildren`, `ServerLevel.tick`, `tickChunk`, `runBlockEvents`, `ServerPlayer.tick/doTick` | architect |
| `game/ctx.rs` | `ServerLevel` + server view for gameplay; sounds, level events | architect |
| `game/level.rs` | `ServerLevel` storage: chunks, block entities, entities, ticks, ticking sets, weather levels | architect |
| `game/dimension.rs` | the three levels, `ServerPlayer.teleport(TeleportTransition)`, `/execute in … run tp` | architect |
| `game/tracking.rs` | `ChunkMap.TrackedEntity`, `ServerEntity.sendChanges`, pairing | architect (A may extend) |
| `game/gamemode.rs` | `ServerPlayerGameMode` (digging, destroyBlock, useItemOn, swing) | architect |
| `game/movement.rs` | `handleMovePlayer` / `handlePlayerPositionChange` | A |
| `game/handlers.rs` | `ServerGamePacketListenerImpl` dispatch | architect |
| `game/player.rs` | `ServerPlayer` state | architect (fields by request) |
| `game/inventory.rs` | player NBT, inventory sync helpers | C |
| `physics/` | `AABB`, `VoxelShape` grid + `collideX`, `BlockCollisions`, `Entity.collide`, `Mth` | A |
| `entity/` | `Entity`, `SynchedEntityData`, `EntityTickList`/sections, `EntityStorage`, `Entity.move` | A |
| `entity/types/` | `ItemEntity`, `ExperienceOrb`, `FallingBlockEntity`, `AbstractArrow`/`Arrow`, `PrimedTnt`, inert unknown types | A |
| `entity/living/` | `LivingEntity`: state, tick/baseTick, travel (`travelInAir`/fluids/climbing), hurt/die, fluids, item use | A |
| `entity/attributes.rs`, `damage.rs`, `effects.rs`, `difficulty.rs` | `AttributeMap`, `DamageSource(s)`/`CombatTracker`, `MobEffect(Instance)`, `DifficultyInstance` | A |
| `entity/ai/` | `Mob` base, `GoalSelector`, goals, controls, `PathNavigation` + `WalkNodeEvaluator`, sensing/targeting, `RandomPos` | A |
| `entity/mobs/` | zombie/husk, creeper, spider/cave spider, skeleton/stray/bogged/wither skeleton, cow/pig/sheep/chicken | A |
| `entity/spawn/` | `NaturalSpawner` (caps, categories, biome spawners, rules), spawn group data | A |
| `combat/` | player combat (`Player.attack`, `hurtServer`, death/respawn, `FoodData`), explosions (`ServerExplosion`), loot hook, admin/commands | A |
| `block/mod.rs` | `BlockBehaviour`/`Block` methods (trait with vanilla defaults), flags | B |
| `block/update.rs` | `Level.setBlock`, `LevelChunk.setBlockState`, `destroyBlock`, ticks, block events, `ChunkHolder.broadcastChanges` | B (shared core) |
| `block/neighbor.rs`, `orientation.rs` | `CollectingNeighborUpdater`, 26.3 `Orientation` | B (shared core) |
| `block/signal.rs` | 26.3 `SignalGetter` | B |
| `block/shapes.rs` | `isFaceSturdy`, `getFaceShape`, `mergedFaceOccludes`, `Direction` helpers | B |
| `block/place.rs` | `BlockPlaceContext`, `BlockItem.place`, standing/wall and double-high items | B (+C for item use) |
| `block/behaviours/` | class behaviours: falling + concrete powder, snowy/spreading, fences/panes/walls/stairs, doors/trapdoors/gates, lever, chest, signs, fire, portals, cauldrons, copper weathering, candles/campfires, vegetation (`vegetation.rs`: every `VegetationBlock` subclass), double plants, growing plants (cactus, sugar cane, cocoa, kelp/vines, bamboo), leaves, farmland, ice/snow, corals, sponges, redstone ore, carpets/ladders/lanterns | B |
| `block/bonemeal.rs` | `BonemealableBlock` dispatch, `BoneMealItem.growCrop/growWaterPlant/useOn` (block side) | B |
| `block/tree.rs` | `TreeGrower` (+ mushrooms, fungi, azaleas): mc-worldgen configured features placed on the live level via a record-and-replay region adapter | gameplay leftovers |
| `block/dispenser.rs`, `block/crafter.rs` | `DispenserBlock` / `DropperBlock` (`dispenseFrom`, registered behaviours), `CrafterBlock` redstone crafting | gameplay leftovers |
| `block/behaviours/composter.rs` | `ComposterBlock` (26.3 `compostable` component, hopper containers) | gameplay leftovers |
| `block_entity/hopper.rs` | `HopperBlockEntity` + the vanilla `Container` view used by hoppers, droppers and crafters (`getContainerAt`, `addItem`, worldly faces, double chests) | gameplay leftovers |
| `entity/portal.rs` | `PortalProcessor`, `NetherPortalBlock`/`EndPortalBlock` destinations, `PortalForcer`, `BlockUtil.getLargestRectangleAround`, cross-level travel of players and entities | gameplay leftovers |
| `item/use_on.rs`, `item/bucket.rs`, `item/entity_interact.rs` | `Item.useOn` of non-block items (tools via `block_transformer`, flint and steel, fire charges, honeycomb, shears, compasses, water bottles), `BucketItem` / `BottleItem` (fluid raycast), `Entity.interact` + name tags | gameplay leftovers |
| `menu/merchant.rs` | `MerchantMenu` / `MerchantResultSlot` over A2's villagers | gameplay leftovers |
| `block/commands.rs` | `/setblock`, `/fill`, `/tick` (`BlockInput`, `TickRateManager` front end) | B |
| `block/weather.rs` | `Level.getBiome` zoom, precipitation, `isRainingAt`, light accessors, `tickPrecipitation` | B |
| `block/props.rs`, `ids.rs`, `vanilla.rs`, `pos.rs` | fast property access, block id constants, generated per-block vanilla data (interfaces, fire odds, buttons, plates, sounds, coral/concrete/stem tables) | B / generated |
| `block/tags.rs`, `registry.rs`, `classes.rs` | block tags as bitsets (+ `TagKey` statics), class binding, generated class table | B / generated |
| `block/difftest.rs`, `testkit.rs`, `bench.rs`, `plant_tests.rs` | vanilla differential scenarios, in-process test world, MSPT benches, world tests | B (tests) |
| `fluid/` | `FluidState`, `FlowingFluid` (water/lava), `LiquidBlock`, `BubbleColumnBlock`, `LiquidBlockContainer` / `SimpleWaterloggedBlock` / `BucketPickup` | B |
| `redstone/` | wire (default + experimental evaluators), diodes, torches, observers, buttons, plates, lamps / note blocks / targets / copper bulbs / lightning rods, TNT priming, pistons; Java collection orders (`java.rs`) | B |
| `block_entity/` | `BlockEntity`, `ChestBlockEntity`, `SignBlockEntity`, `ComparatorBlockEntity`, `PistonMovingBlockEntity`, generic | B (container items: C) |
| `ticks.rs` | `LevelTicks`, `LevelChunkTicks`, `ScheduledTick`, `SavedTick`, block/fluid tick runners, `tickChunk` random ticks + precipitation, `TickRateManager` | B |
| `item/` | `ItemStack` + `DataComponentPatch`, component codecs, `HashOps`, `Tool`; `use_item.rs` (`useItem`, start/complete/release using, consumables, equipment swap, cooldowns), `maps.rs` (map saved data — not yet), `packets.rs` (`OpenBook`, `Cooldown`) | C |
| `menu/` | `AbstractContainerMenu` (clicks, data slots, sync), `InventoryMenu`, `ChestMenu`, `CraftingMenu` + `ResultSlot` (`crafting.rs`), `Inventory` ops; anvil/smithing (`combiner.rs`), enchanting, grindstone/stonecutter/loom/cartography (`station.rs`), furnace, brewing, beacon (+ `BeaconBlockEntity`), barrel/shulker/hopper/dispenser/dropper (`container.rs`, `ItemsBlockEntity`), crafter, lectern; their block behaviours (`blocks.rs`); serverbound menu packets (`packets.rs`); differential cases (`diff_tests.rs`) | C |
| `item/resources.rs` | `ReloadableServerResources` (+ tags of every registry, dynamic registry names) | C |
| `loot/` | `LootTable`/pools/entries/functions/conditions, number providers, `RandomSequences`, block/entity/chest drop entry points (`world.rs`) | C |
| `predicate/` | item/block/location/entity/damage-source predicates, `NbtUtils.compareNbt` | C |
| `enchant/` | `Enchantment` registry, `EnchantmentHelper` (levels, `selectEnchantment`, costs) | C |
| `recipe/` | `RecipeManager`, all recipe types (incl. 26.3 `minecraft:brewing`), recipe property sets, `CraftingInput`, assembling/remainders; `FurnaceBlockEntity` (`furnace.rs`), `BrewingStandBlockEntity` (`brewing.rs`) | C |
| `command/` | Brigadier (`reader`, `tree` + generated `tree_gen`), argument types (`args`, `selector`, `blocks`, `item_predicate`, `snbt`, `nbt_path`), `CommandSourceStack` (`source`), execution + `/execute` (`exec`), commands (`cmds*.rs`; `/advancement`, `/title`, `/playsound`, `/reload` in `cmds_misc.rs`), data-pack functions + macros + `#load`/`#tick` (`functions.rs`), tab completion (`suggest`), scoreboard + command storage saved data | C |
| `advancement/` | stats (`ServerStatsCounter`), recipe book + `UpdateRecipes` (`recipe_book.rs`), advancement tree/layout/wire format (`tree.rs`), `PlayerAdvancements` (`progress.rs`), criterion triggers (`triggers.rs`) | C |
| `game/commands.rs` | console/player entry points, string-form admin commands (called after vanilla parsing), `/skin`, Commands packet | C |

## 3. Tick order (vanilla 26.3)

```
Game::tick_server
 ├─ handle queued messages (packets are processed between ticks, like vanilla's task queue)
 ├─ game time / world clocks (+ SetTime every 20 ticks)
 ├─ chunk load results → Level::activate_chunk (block entities, ticks) + entities spawned
 ├─ tick_levels: for each level (overworld, the_nether, the_end)
 │    ├─ ticking sets from player positions (PLAYER_SIMULATION tickets: entity ticking ≤ sim
 │    │  distance, block ticking ≤ sim + 1; spectators only if spectators_generate_chunks)
 │    └─ tick_level (ServerLevel.tick):
 │         border (static) → weather (advanceWeatherCycle) → block ticks (65536) → fluid ticks
 │         → chunk source: random ticks (tickChunk) → broadcastChangedChunks → ChunkMap.tick
 │           (entity + player tracking, sendChanges) → block events → entities
 │           (ServerPlayer.tick for players: game mode tick, menu broadcast/stillValid; then the
 │           entity tick list in insertion order) → block entities
 ├─ apply_deferred (dimension changes, kicks queued by gameplay code)
 ├─ tick_players (ServerGamePacketListenerImpl.tick): BlockChangedAck → doTick (xp delay,
 │  swing, item/xp touching, menu validity, equipment changes, experience sync) → floating
 │  kick → keep-alive → throttles → idle kick
 └─ pregen, chunk tickets/unloading, chunk sending, admin hook, latency, autosave
```

Differences that are documented, not hidden: vanilla interleaves players in the entity tick list
by join order (mcrs ticks players first); chunk loading completes asynchronously instead of inside
`chunkSource.tick`.

## 4. Core systems

### Blocks
- `trait BlockBehaviour` (block/mod.rs): placement (`state_for_placement`, `can_survive`,
  `can_be_replaced`, `set_placed_by`), updates (`update_shape`, `neighbor_changed`, `on_place`,
  `affect_neighbors_after_removal`, `update_indirect_neighbour_shapes`), ticks (`tick`,
  `random_tick`, `is_randomly_ticking`, `trigger_event`), interaction (`use_without_item`,
  `use_item_on`, `attack`, `player_will_destroy`, `destroy`), entity hooks (`entity_inside`,
  `step_on`, `fall_on`), shapes (`collision_shape`), redstone (`own_signal`, `signal`,
  `direct_signal`, analog output), bone meal (`is_valid_bonemeal_target`,
  `is_bonemeal_success`, `perform_bonemeal`), drops (`drops` = the loot table by default,
  `player_destroy`). Every default is vanilla's default (`random_tick` does nothing).
- Drops: `behaviours::drop_resources` (block entity read from the level) /
  `drop_resources_with` (captured block entity + breaker, like `Block.dropResources`) pop the
  loot of `BlockBehaviour::drops`; the player break path captures the block entity before the
  block goes and calls `player_destroy`.
- Binding: `behaviours::bindings()` lists `(vanilla class, &STATIC_BEHAVIOUR)`. Unbound classes
  get `behaviours::DEFAULT` (`Plain`), whose placement uses the pre-framework heuristic until the
  class's `getStateForPlacement` is ported (see `block/place.rs` docs).
- Changing blocks: always `ctx.set_block(pos, state, flags)` (or `set_block_and_update`,
  `destroy_block`, `remove_block`). It runs the full vanilla pipeline: block-entity side effects,
  `affectNeighborsAfterRemoval`, `onPlace`, client sync (batched per section like
  `ChunkHolder`; single change → `BlockUpdate`, several → `SectionBlocksUpdate` + block-entity
  packets), neighbour updates through the `CollectingNeighborUpdater` (`max-chained-neighbor-
  updates`), shape updates with the 512 recursion limit. `Level::raw_set_block` is for storage
  code only.
- Scheduled ticks: `ctx.schedule_tick(pos, block, delay)` / `schedule_fluid_tick`; run order is
  vanilla's (per chunk DRAIN_ORDER, containers merged by INTRA_TICK order, only in
  entity-ticking chunks); saved/loaded with the chunk.
- Block events: `ctx.block_event(pos, block, b0, b1)`; run after chunk ticking, broadcast within
  64 blocks when `trigger_event` returns true.
- Sounds: `ctx.play_sound` / `play_block_sound` (vanilla `playSeededSound`; pitch randomness uses
  the level random where vanilla does).

### Block entities
- `trait BlockEntityLogic` (load/save of the keys it owns, `update_tag`, `sends_update_packet`,
  ticking, `container`). Stored per chunk (`LoadedChunk::block_entities`), created by
  `ensure_for_state` when a block with a block entity is set, removed with side effects
  (`pre_remove_side_effects` drops container contents). Unknown types: `GenericBlockEntity`
  (kept verbatim). Client sync: chunk packets carry `update_tag()`; `send_update` /
  the block-change batch sends `BlockEntityData`.

### Entities
- `Entity { base: EntityBase, logic: Box<dyn EntityLogic> }`. `EntityBase` holds what vanilla's
  `Entity` fields hold (position, delta, rotations, collisions, fall distance, synched data,
  tracking state, preserved raw NBT); `EntityLogic` is the subclass (tick, save/load of owned
  keys, spawn data, player touch, gravity/drag, step height).
- Storage: `EntityStore` (generational handles, vanilla int ids from `ctx.ids`, UUID index,
  `SectionPos` index with vanilla query margins/order, insertion-ordered tick list). During its
  tick an entity is *taken out* (`take`/`put_back`), so code can borrow `ctx` mutably; removal is
  done by the tick loop after `put_back` (`ctx.remove_entity` sends `RemoveEntities`).
- Spawning: `ctx.add_fresh_entity(entity)` (vanilla `addFreshEntity`: tracked and paired
  immediately). Persistence: `entities/*.mca` per chunk via mc-anvil, loaded with the chunk,
  saved on autosave/unload/stop; unknown types are inert but saved back byte-for-byte.
- Physics: `entity::motion::move_self` (vanilla `Entity.move`: collisions with step-up and axis
  order, world border, on-ground/supporting block, fall distance + `fall_on`), `physics::collide`
  for raw collision queries.
- Tracking: per-type range/interval/delta tracking from mc-data; `send_changes` is a literal
  `ServerEntity.sendChanges`. Players use the same code (`Ctx::track_players`).

### Living entities, mobs and combat (A)
- Living state lives in `EntityBase::living: Option<Box<LivingState>>` (attributes, effects,
  equipment, hurt/death timers, combat tracker, the entity's own `random`), so block hooks and AI
  queries see it without downcasting. Players keep theirs in `Player::combat` (`PlayerCombat`).
- Hurt: `living::hurt::hurt_server` (mobs) / `combat::player::hurt_player` (players) are literal
  `LivingEntity.hurtServer` ports (invulnerability window, armor/toughness, resistance,
  absorption, shields, knockback, damage events). Subclass hooks: `HurtHooks` (sounds, xp, loot
  extras, `before_actually_hurt`, `after_hurt`). Damage from code that cannot reach the entity
  (block hooks during its tick) is queued as `Pending` and applied by the entity.
- Damage anywhere: `combat::hurt(ctx, Target, &DamageSource, amount)` (`Target::Player(i)` /
  `Target::Entity(handle)`); effects: `combat::add_effect_to`; fire: `combat::ignite_for_seconds`.
- Mobs: a mob type is a struct holding `ai::Mob` (move/look/jump/body controls, navigation,
  sensing, target, persistence) plus its goal selectors, implementing `MobLike` (vanilla `Mob`
  subclass hooks) and `HurtHooks`; `impl_mob_logic!(Type)` writes the `EntityLogic` glue
  (`mob_tick` = `Mob.tick` → `LivingEntity.tick` → `aiStep`, NBT, finalizeSpawn, despawn,
  spawn rules). Goals are `Goal<T>` (generic goals work for every `MobLike`); the selector is
  taken out during its tick (`mem::take`) so goals can mutate the mob.
- Navigation: `ai::nav` (`Navigation` = `PathNavigation`/`GroundPathNavigation`/
  `WallClimberNavigation`, `walk.rs` = `WalkNodeEvaluator`, A* in `nav/mod.rs`).
- Spawning: `entity::spawn::tick_chunks` replaces `ServerChunkCache.tickChunks` (spawn state,
  shuffled spawning chunks, `NaturalSpawner.spawnForChunk`, then the random ticks).
- Projectiles: `types::arrow` (owner by UUID, many-entity hit scan, piercing, pickup);
  explosions: `combat::explosion::explode(ctx, Option<Source>, center, radius, fire, Interaction)`
  (`ServerLevel.explode` with the default damage source/particles/sound).
- Randomness: the level random (`ctx.level.random`) only where vanilla uses `level.random`;
  everything else uses the entity's own random (`LivingState::random`, `ArrowEntity::random`),
  in vanilla's draw order (short-circuit evaluation is kept).

### Brains, villagers, more mobs, vehicles (A2)
- Brain mobs (`entity::ai::brain`): the mob holds a `BrainState` (memories with TTLs, activity
  state, schedule) and a `Brain<T>` (sensors + behaviours) that is taken out during its tick like
  a goal selector; `BrainMob` adds `make_brain` / `after_brain_made`. Behaviours are `Behavior<T>`
  (`OneShot` closures with memory conditions, `Timed` tasks with `start/tick/can_still_use/
  stop`, `Gate`/`RunOne` with `ShufflingList`); per priority they run in Java `HashMap` bucket
  order of their activity names. Another mob's brain is reached with `brain::with_other` /
  `read_other` (downcast through the store). Navigation paths are stored by serial
  (`Navigation::path_serial`) so the `PATH` memory can be shared with other mobs' behaviours.
- POIs: `Level.poi` (`entity::poi::PoiManager`) mirrors vanilla's `PoiManager` (sections keyed
  like a Java `HashSet`, tickets, `sectionsToVillage`); hooks: chunk load (consistency check),
  block-state change (`updatePOIOnBlockStateChange`), save / unload; a writer thread stores
  `<dimension>/poi/`.
- Hooks every mob type can implement (`MobLike`, forwarded by `impl_mob_logic!`):
  `construct_random` (constructor random draws before the yaw), `tick_move_control` (custom move
  controls: cube mobs), `custom_jump_from_ground` / `custom_jump_in_lava`, `player_touch`,
  `pushed_by` / `on_push` (doPush both ways), `on_death_removal` (remove(KILLED): slime splits),
  `before_ai_step`, `after_set_target` (vanilla setTarget overrides that run on every call),
  `hurt_override` (hurtServer overrides; call `living::hurt::hurt_server` for `super`),
  `is_sensitive_to_water`, `spawn_obstruction`, `target_filter` (selectors that need the mob, via
  `NearestAttackableTargetGoal::with_mob_filter`), pickup (`wants_to_pick_up`, `can_hold_item`,
  `pick_up_item`, `preferred_weapon_tag`, `can_use_slot`), `baby_voice_base`.
- `killedEntity`: `living::hurt::die` asks `mobs::killed::killed_entity(ctx, killer, victim,
  victim_logic)`; a mob that kills in melee is mid-tick, so it lends its random around the
  attack (`killed::begin` / `end`). Players get the `minecraft:killed` stat; zombies convert
  villagers.
- NeutralMob anger (`mobs::neutral`): `Anger` (end time + target UUID), `update_persistent_anger`,
  `ResetUniversalAngerTargetGoal`; used by iron golems and endermen.
- Riding (`entity::riding`): entity riders use `EntityBase::vehicle/passengers`, players
  `PlayerCombat::vehicle`; the entity tick loop skips passengers and ticks them after their
  vehicle (`tick_passengers` = `tickPassenger` + `positionRider`); every change sends
  `SetPassengers`, and tracking pairing includes it. Minecarts are `types::minecart` (old
  behaviour); boats are not implemented.
- Entity NBT block states use the 26.3 `BlockState.CODEC` (`persist::block_state_tag`).

### Items and components
- `item::ItemStack { item, count, added, removed }`; component values are kept in their
  **persistent NBT form** (lossless save of vanilla-written components); conversion to/from the
  network form happens at the protocol boundary (`to_network`/`from_network`) with per-type codecs
  (`item/components.rs`). Components mcrs cannot convert are never dropped silently: network-only
  values from clients are kept as bytes (`mcrs:network_components` in NBT), NBT values that cannot
  be encoded are left out of the packet and logged once.
- `HashedStack` hashing (CRC32C `HashOps`) for container click validation (`item/hash.rs`);
  unhashable components make the slot resync instead of corrupting it.

### Menus
- `menu::Menu` = slots (`Source::Player(storage index)` or `Source::BlockEntity(pos, index)`)
  + carried + quick-craft state + remote state. `click.rs` is the literal `doClick` port (all
  inputs, `moveItemStackTo`, `quickMoveStack` of `InventoryMenu`/`ChestMenu`); sync follows
  `broadcastChanges` / `sendAllDataToRemote` with state ids, remote hashed slots and
  `transferState` on close.
- `Player.inventory` is indexed by `InventoryMenu` slot (0 result, 1–4 grid, 5–8 armor, 9–35
  main, 36–44 hotbar, 45 offhand); `menu::inventory` maps vanilla `Inventory` indices onto it.
- Opening: `menu::chest::open_menu(ctx, player, title, |ctx, id| build)` (vanilla
  `openMenu`), closing: `close_container` (server) / `do_close_container` (client).
- `MenuKind` decides the menu type, data slots (`data_count`/`data_values`), `slotsChanged`,
  `clickMenuButton`, `removed`, `stillValid` and quick-move; `SlotKind` carries the slot class
  (`Result`, `FurnaceResult`, `Filter(..)` = vanilla `mayPlace` overrides). Per-menu state that
  vanilla keeps in fields/`DataSlot`s lives in `Menu.state` (`MenuState`). `broadcast_ref`
  (`&self`) is vanilla's `broadcastChanges()` and may be called from inside `slotsChanged`.
- Block entities with menus (furnace, brewing stand, beacon, barrel, shulker box, hopper,
  dispenser/dropper, crafter, lectern) are C's `BlockEntityLogic` implementations;
  `menu::container::logic_for` is consulted first by `block_entity::logic_for`.
- Advancement triggers are plain functions in `advancement/triggers.rs`
  (`trigger(ctx, player, "minecraft:<type>", |criterion, ctx| matches)`); progress is flushed
  at the end of each player tick (`advancement::progress::flush`).

### Players and dimensions
- `Player` (game/player.rs) holds connection and `ServerPlayer` state. Movement is validated
  server-side (`game/movement.rs`). Digging/use go through `game/gamemode.rs`.
- Levels: overworld + nether + end (noise generators for the nether/end even in flat worlds, as
  vanilla's presets). `Game::change_dimension` implements the respawn-packet flow; gameplay code
  requests it with `Deferred::ChangeDimension`.

### Item interactions, portals, trees, trading, hoppers (gameplay leftovers)
- `ServerPlayerGameMode.useItemOn` (`game/gamemode.rs`) calls the block's `use_item_on` /
  `use_without_item` first, then `item::use_on::use_on` (vanilla `ItemStack.useOn`); buckets and
  bottles are routed from `item/use_item.rs` to `item/bucket.rs`. Tool conversions are data
  driven: the 26.3 `minecraft:block_transformer` registry (hoe / shovel / axe / scraping /
  wax-off) is evaluated by `use_on::transform_block`.
- Portals: block hooks only mark the entity (`EntityBase.portal` / `PlayerCombat.portal`); the
  portal time is counted in the entity's / player's tick and the travel itself is a
  `Deferred::Portal` applied with the whole `Game` (`entity::portal::travel_player` /
  `travel_entity`), which loads the destination chunks synchronously, searches / creates the
  exit portal through the destination level's POI manager and teleports.
- Feature placement on the live level (`block/tree.rs`): the 3×3 chunks around the origin are
  snapshotted into mc-worldgen `ProtoChunk`s, the configured feature runs with live semantics
  (`place_feature_live`, write log, `destroy_block` with drops), and the write log is replayed
  on the level in order with the vanilla flags; nothing is written if the feature fails.
- Hopper transfers run on a `hopper::Io` view: the ticking hopper is taken out of the level
  (`Io.me`), every other container is read and written in place, and `Loc` models vanilla's
  container kinds (single block entity, `CompoundContainer`, composter in / out / empty).
  Droppers and crafters reuse `hopper::add_item`.
- Inside-block effects: `entity::living::travel::check_inside_blocks` (entities, now also item
  entities after their move) and `combat::player::player_block_effects` (players) test vanilla's
  `getEntityInsideCollisionShape` (`inside_shape_intersects`), call `entity_inside`, and apply
  fire / lava / water effects in `InsideBlockEffectType` order. Effects that need the entity's
  logic (e.g. the hopper picking up an item entity) are queued as `Pending` and run right after
  the hook (`apply_pending`).

## 5. How to …

**Add an entity type (A).** Create `entity/types/<name>.rs` with a struct implementing
`EntityLogic` (`define_data` for its synched slots ≥ 8, `tick` calling `base_tick` where vanilla
calls `super.tick()`, `save`/`load`/`owned_keys`, `spawn_data`, `default_gravity`, `air_drag`).
Register it in `entity/types/mod.rs::create`. Unknown keys survive automatically. Add a unit test
(NBT round trip) and, if it moves, a physics test.

**Add a mob (A).** Create `entity/mobs/<name>.rs`: a struct with `mob: ai::Mob` and its
`GoalSelector`s, `impl HurtHooks` (sounds, xp, loot extras) and `impl MobLike` (`ai`, `goals`,
`register_goals` in vanilla insertion order, `define_type_data` for slots ≥ 16, `save_mob`/
`load_mob` + `type_keys`, `finalize` calling `mobs::base_finalize` where vanilla calls
`super.finalizeSpawn`, `walk_weight`, `is_monster`, …), then `crate::impl_mob_logic!(Type);` and
an arm in `mobs::create`. Attribute defaults come from the generated `AttributeMap` data. Check
the behaviour in `tests/combat.rs` (protocol client) and, for deterministic motion, in
`tests/physics_diff.rs` (vanilla side by side).

**Add a block behaviour (B).** Write a unit struct implementing `BlockBehaviour` in
`block/behaviours/<family>.rs`, add `(class name, &STATIC)` to `bindings()`. Port
`getStateForPlacement`, `updateShape`, `canSurvive` and whatever the class overrides; use the
`Ctx` helpers (`set_block`, `schedule_tick`, `has_neighbor_signal`, `play_block_sound`).
Subclasses that differ from their parent must be bound separately, or switched on inside one
behaviour (`vegetation::kind`, `double_plant.rs`). Use `props::*` / `ids::*` / `tags::keys::*`
in hot paths (no string lookups), cite the vanilla method, and add a deterministic
`block/difftest.rs` scenario when the behaviour does not depend on random ticks.

**Add a block entity type (B).** Implement `BlockEntityLogic` in `block_entity/<name>.rs` and
map its type id in `block_entity::create_for_state`/`load`. Keep `owned_keys` exact so unknown
keys are preserved and removed keys disappear.

**Add a menu (C).** Add a `MenuKind` variant (menu type name, slot layout built like the vanilla
constructor), its `quickMoveStack` in `menu/click.rs::quick_move_stack`, `still_valid` and
`removed`. Open it with `menu::chest::open_menu`. Data slots: return their count from
`MenuKind::data_count` and their values from `Menu::data_values`; sync is automatic.

**Add a command (C).** The tree is vanilla's (generated from the official server's live
dispatcher: `tools/oracle-c/run.sh tree` + `gen_commands.py` → `command/tree_gen.rs`), so parsing,
permissions, error messages, the Commands packet and tab completion need no per-command code.
Implement the behaviour in `command/cmds.rs::dispatch` (match the root literal, look at
`path` for the subcommand) and read typed arguments by node name with the accessors in
`command/exec.rs` (`int`, `double`, `string`, `vec3`, `block_pos`, `entities`, `players`,
`score_holders`, …). Output with `exec::success(g, src, component, broadcast)`; errors are
`CmdError`s (`exec::tr(key, args)`) — the chain reports them like vanilla (silent once forked).
Gameplay effects must go through `Game`/`Ctx` APIs (`change_dimension`, `menu::inventory::add`,
`ctx.set_block`), never by editing state directly. Unimplemented mechanics answer
`exec::not_implemented("…")`.

**Drops (A/B → C).** Blocks: `loot::block_drops(ctx, pos, state, &tool, breaker, explosion)`
before the block entity is removed; entities: `loot::entity_drops(ctx, snapshot, table, seed,
DeathContext)`; containers with a `LootTable`: `loot::unpack_container(ctx, pos, player)` before
reading items.

**Add a data component codec (C).** Add the type to `item/components.rs::codec_of` (and hashing
in `item/hash.rs`). Round-trip tests against vanilla NBT/network bytes are mandatory.

## 6. Threading rules

- Gameplay code runs on the game thread only. Never block it on I/O: chunk/entity loading and
  saving go through `Level` (worker/IO pools); results are applied at tick start.
- `Ctx` is not `Send` and must not be stored. Do not hold references into `ctx.level` across a
  call that takes `&mut Ctx` (take/put back, clone the small value, or restructure).
- Behaviours are `Send + Sync` statics without interior mutability; per-block state lives in the
  block state or the block entity. Block entity logic must be `Send + Sync` (chunk encoding reads
  update tags in parallel).

## 7. Invariants

- No panics on network or file input; every input-driven allocation is bounded (packet decoders,
  NBT limits, entity/tick lists from disk are validated).
- Block changes only through `Ctx::set_block*`; entity removal only through the tick loop /
  `Ctx::remove_entity`; menus are taken out of the player for clicks (`take_menu`/`put_menu`).
- A chunk's entities are loaded exactly once (`LoadedChunk::entities_loaded`); duplicates by UUID
  are skipped like vanilla.
- State ids: every slot/content packet increments the menu's 15-bit state id; carried updates do
  not (vanilla).
- Saved data written by mcrs must be readable by the official 26.3 server (and vice versa).

## 8. Testing

- Unit tests next to the code (`cargo test -p mc-server --lib`): physics (float-exact against
  vanilla box math), tick ordering, item codecs/hashes, shapes/sturdy faces, entity store,
  persistence round trips.
- End-to-end (`tests/gameplay.rs`, ports 25770–25779): the real binary + the protocol test client
  cover survival break → drop → pickup, collision rollback, clicks/drag with state ids, chest
  open/put/take/persist across restart, falling sand, two-client entity tracking, nether via
  command. `tests/e2e.rs` covers join/chat/commands/persistence.
- Differential: `tests/vanilla_diff.rs` (`--ignored`) against the official server; extend it when
  a gameplay feature can be compared packet-for-packet. Block-level behaviour (redstone,
  pistons, fluids, plants, attachments): `block/difftest.rs` (`cargo test -p mc-server --lib --
  --ignored block::difftest --nocapture`, port 25820) runs the same `/setblock`/`/fill`
  scenarios on the official server (`/tick freeze` + `/tick step 1`, region files) and in
  process, comparing every block state of each scenario box after every tick.
- Block MSPT benches: `cargo test -p mc-server --lib -- --ignored block::bench --nocapture`
  (10k-component redstone build, water flood, lake drop, primitives).
- Benchmark: `cargo test -p mc-server --lib -- --ignored mspt_2000_items --nocapture`
  (2,000 item entities, real `Game`).
- Agent C's oracle (`crates/mc-server/tools/oracle-c/`, port 25840) runs vanilla code in the
  official jar: `menus` (anvil/enchanting/grindstone outcomes for `menu_spec.json` →
  `menu_expected.json`, checked by `menu::diff_tests::menu_differential`), `decode-recipes`
  and `decode-advancements` (decode mcrs' `UpdateRecipes`/`UpdateAdvancements` payloads with
  vanilla's stream codecs and compare with the server's own data). `tests/menus.rs` (port
  25841) is the menu/item-use/advancement/function end-to-end test.
- New vanilla data the code needs comes from the jar: `crates/mc-server/tools/gameplay_dump.sh`
  regenerates `block/classes.rs` (class chains, block items, movement constants, interaction and
  place sounds, standing/wall items).
- Agent A2's server-level tests (`--ignored --test-threads=1`, ports 25800–25819, temp worlds in
  `run/gameplay-a2/`, shared harness `tests/a2_common/`): `tests/villager.rs` (job sites, beds,
  generated trades, golem summoning, zombie villager infection / cure vs the official server),
  `tests/mobs_a2.rs` (slime / magma cube sizes and splitting, endermen; `a2_probe` runs ad-hoc
  console scripts on either server via `A2_PROBE`), `tests/vehicles.rs` (tick-stepped minecart
  track), `tests/riding_e2e.rs` (riding and bows with the protocol client),
  `tests/villager_bench.rs` (MSPT, 200 villagers).
