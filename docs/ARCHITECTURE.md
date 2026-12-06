# Architecture

How the project is built, and how to extend it without breaking the conventions in `CLAUDE.md`.

## Crates

| Crate | What it is |
|---|---|
| `dow4-reader` | cdylib injected into `DawnOfWar4.exe`: IL2CPP reader, overlay, and automation |
| `dow4-inject` | Injector (LoadLibraryW + CreateRemoteThread), command client (writes `runtime/cmd_*`, waits for the output file), and the GAMEMASTER fitter (`gmfit.rs`, serde_json) |
| `dow4-disasm` | Disassembles GameAssembly.dll methods by `Class::Method` or `0xRVA` (iced-x86), annotated from dump.cs |
| `dow4-crash` | Summarises a Unity `crash.dmp` (minidump crate): exception, faulting thread name, threads |
| `vendor/hudhook` | hudhook 0.9.3 with "DOW4 patch" fixes (constant-buffer backup, no D3D calls on empty frames) via `[patch.crates-io]` |

## Threads inside the game

1. **Loader thread**: `DllMain` only spawns `start()`. Nothing else happens under the loader lock.
2. **Worker** (`worker.rs`): the only thread that calls IL2CPP (attached with `il2cpp_thread_attach`). It builds the class index, writes `dump.cs`, refreshes snapshots, serves `cmd_*` files, and runs the automation ticks. Each handler is inside `catch_unwind`.
3. **Render thread** (Unity `UnityGfxDeviceWorker`, hudhook Present hook, `ui.rs`): draws from cached snapshots behind `Arc`s, with guarded memory reads only. The draw is inside `catch_unwind`.
4. **Main thread** (Unity main / IL2CPP VM thread): our hook on `LocalCommandHandler.Update` (`autocast.rs`) runs the original first, then drains the request queue and invokes game constructors and `ActionLauncher.Add`. Requests are plain data (ids and strings), never managed pointers.

On eject: the worker removes the Update hook, waits for in-flight calls to reach 0, detaches from IL2CPP, then calls `hudhook::eject()`.

## dow4-reader modules

| Module | Role |
|---|---|
| `lib.rs` | `DllMain`, logging setup, hook install (DX11 or DX12) |
| `il2cpp.rs` | Exported `il2cpp_*` API resolved with GetProcAddress (add new exports to the `api!` list) |
| `mem.rs` | Guarded reads (`read_bytes`, `read`, `read_ptr`, strings, hexdump) |
| `index.rs` | Class, field and method index; `Kind` decoding (enums carry their class, structs carry theirs); `dump.cs` writer |
| `shared.rs` | Shared state between threads, settings loading, per-faction automation profiles (`PROFILE_BOOLS/INTS`, `switch_profile`, `runtime/profiles/<Faction>.ini`), logging, `fmt` (enum names, struct fields) |
| `player.rs` | PLAYER snapshot plus field-by-name helpers (`field`, `obj_field`, `int_field`, `class_full`, `dict_entries`), and enum literal decoding |
| `units.rs` | UNITS snapshot (unit pool, health, attached, bunker, retreating), `list_items`, `hashset_ints`, shared `damage_model_map` / `dm_health` |
| `buildings.rs` | BUILDINGS snapshot (structure states, phase and progress, health, busy flags), read-only |
| `wargear.rs` | WARGEAR snapshot: every upgrade slot of the local player's units and buildings (tag, state, installed, options, progress), via the dossier's `Ctx` walker. Read-only |
| `enemy.rs` | ENEMY snapshot: enemy slots by the game's relationship table, with each one's resources, units and buildings (per-slot calls into `player`/`units`/`buildings`). Read-only |
| `dossier.rs` | UNIT DOSSIER (every linked object) and the generic walkers (`Ctx`, crate-visible via `Ctx::new`: pools, Dictionary, MultiDictionary, ConcurrentDictionary, LINKED scan), plus the auto-cast scan and retreat states |
| `autocast.rs` | Main-thread hook and request queues (auto-cast and retreat actions; separate queues for `StartUpgradeAction`, `StartResearchAction` and `StartProductionAction`, resolved by `install_upgrade` / `install_research` / `install_production` so a failure there never affects auto-cast/retreat); auto-cast feature tick |
| `autoretreat.rs` | Auto-retreat feature tick (arming, retry, skips, status) |
| `research.rs` | Research snapshot: per building, its research options (status, cost, dependency, researched/researching) and progress entries, via `Ctx` |
| `autoresearch.rs` | BUILDINGS > AUTO auto-research tick: idle finished buildings only, first eligible option in the building's order, requisition/power reserve, one start per pass, tick-based pacing, back-off; sends through `autocast::queue_research` |
| `weapondata.rs` | Smart wargear scoring with the game's HUD damage ratings (`UIBalancingData` of `KingArt.Data.ModelData`/`VehicleData`, `UpgradeData.VisualBalancingModifiers`, all via `DataByName` registries) weighted by enemy HP share per HUD class; also the diagnostic DPS model: data registries (`AbstractSimulationData<T>.DataByName` via `class_get_parent`), option -> weapon sets (ConvertUnit / ReplaceVehicle / ReplaceModelInUnit), weapon stats, enemy mix from live DamageModels, the game's armour and invulnerable-save formulas, `autowargear smart` report. Read-only |
| `production.rs` | Production snapshot (read-only): our producers (`_entityIdToProducerId` -> `_producers`, own `_entityId` self-check), their unit options (`_productionOptions._activeList`, decoded ids: status, cost, population, limited, spawns-building) and production entries (`_productionProgress`, option+identifier+producer self-check) |
| `autounits.rs` | BUILDINGS > AUTO "AUTO-SMART-UNIT-PURCHASE": scores every option of idle producers against the enemy mix and our army (HUD ratings, HP, upkeep, bank-relative power price, designer role tags), starts the best through `autocast::queue_production`, or publishes a saving claim (`active_claim`) that auto-wargear honours; `report` is a dry pass |
| `stats.rs` | Read-only game statistics and match outcome: `StatisticSystem` ValueTuple-keyed dictionaries (Produced/Lost per identifier per slot, per-slot totals), kills by type, army-rating graphs, `OutcomeSystem` verdict. Generic tuple key layouts resolve through `field_get_type` → `class_from_type` |
| `map.rs` | MAP snapshot (worker, ~1 s while the page is shown or GAMEMASTER is on): our and enemy units and buildings with positions, health and "hit in the last 5 s"; fight zones (`cluster`, single linkage within 45, unit-tested); enemy squads within 90 of our HQ/production. `ui.rs` `draw_map` only draws it |
| `gamemaster.rs` | GAMEMASTER coordinator (proposals from autounits/autowargear rows, tiers, one scale, backlog guard, saving, grant tokens `permits`/`controlling`, `GM_ARMED`) and learning (model.txt loader, `context` with Thompson profile, `learned_value` with exploration, `learned_prior`, `refit_in_background`) |
| `gmrecord.rs` | GAMEMASTER recorder: append-only JSONL per match in `runtime/gm/` (match / sample every 10 s / outcome), continued across re-injects; `gm history` |
| `resourcepoints.rs` | Read-only resource-point data: what a listening-post option builds (`ReplaceStructureActionConfigSimulationData` -> `StructureSimulationData`: `ResourceProducerSimulationData`, phases HP/armour, `UpgradeSlotsSimulationData`), upgrade walk through our option pool, `best_post`, the `autowargear posts` report |
| `autowargear.rs` | WARGEAR > AUTO auto-buy tick: single-choice Free slots (Single/Loadout), per-kind switches, requisition/power reserve (raised to the unit-purchase saving claim while that switch is on: "held for … (units first)"), one purchase per pass, back-off; sends through `autocast::queue_upgrade` |
| `theme.rs` | Faction palettes and fonts, style, contrast tests |
| `ui.rs` | Overlay: side nav pages (PLAYER, UNITS, BUILDINGS, ENEMY, WARGEAR, GAMEMASTER, MAP, CLASSES, MEMORY, LOG); LIST/AUTO sub-tabs on UNITS, BUILDINGS and WARGEAR (each AUTO tab sets a `*_visible` flag so its feature's status pass runs while shown); dossier and inspector windows, scale |

## Commands (`dow4-inject.exe …`)

| Command | Does |
|---|---|
| `inject` / `eject` / `status` / `clean` / `log [N]` | Lifecycle |
| `dump` | Rewrite `runtime/dump.cs` |
| `find TEXT`, `statics CLASS…`, `inspect ADDR…`, `enum CLASS…`, `dict ADDR`, `hex ADDR [BYTES]` | Generic exploration (`find` is a plain case-insensitive substring, not a regex; `hex` is the MEMORY page's guarded dump, 16–4096 bytes, default 256) |
| `player`, `units`, `buildings`, `enemy`, `wargear`, `unit ID\|NAME [open]` | Snapshots (the same data the pages show). `unit` takes a unit id, or an entity id (the first id `units` prints), which it resolves and notes |
| `autocast scan\|on\|off\|status\|hook\|reinforce on\|off\|one EID ABILITY` | UNITS > AUTO: auto-cast all |
| `autoretreat status\|on\|off\|pct N\|test UNITID` | UNITS > AUTO: auto-retreat |
| `research` | Research options of the local player's buildings (BUILDINGS > AUTO data) |
| `autoresearch status\|on\|off\|reserve req\|power N\|test BUILDINGENTITYID OPTIONID` | BUILDINGS > AUTO: auto-research on all buildings |
| `map` | Positions, fight zones and enemy squads at our base (MAP page data) |
| `stats` | Game statistics per slot and unit type, army ratings, outcome (read-only) |
| `gm history\|report\|model\|on\|off\|learn on\|off\|record on\|off` | GAMEMASTER: recorded matches / the decision with all proposals / the learned model and match context / the coordinator switch / learning / the recorder |
| `gm fit` | Local (no game needed): learn from `runtime/gm/*.jsonl` and write `runtime/gm/model.txt` (`dow4-inject/src/gmfit.rs`, unit-tested; also run automatically after each recorded result) |
| `production` | Our production buildings, their unit options (status, base cost, population) and production entries, with self-checks |
| `autounits report\|status\|on\|off\|reserve req\|power N\|test BUILDINGENTITYID OPTIONID` | BUILDINGS > AUTO: AUTO-SMART-UNIT-PURCHASE. `report` is read-only (no send, claim untouched); `status` runs a real pass; `test` builds one named option on one unselected building |
| `autowargear posts` | Read-only: every building option that builds or upgrades a structure, what it produces, the upgrades on the way, and the chosen listening post per requisition point |
| `autowargear smart` / `autowargear smart on\|off` | Read-only smart wargear report (enemy mix, data self-check, every multi-choice option's score) / the smart switch (armed; `SMART_ARMED` in autowargear.rs) |
| `autowargear test` / `autoresearch test` / `autoretreat test` | One forced action on one named target (refused if that unit/building is selected). These change the match: announce first |
| `autowargear status\|on\|off\|kind wargear\|models\|nob\|buildings on\|off\|reserve req\|power N\|test ENTITYID SLOTID` | WARGEAR > AUTO: auto-buy wargear (`test` buys one slot if it is a valid, unselected candidate) |
| `page player\|units\|auto\|list\|buildings\|enemy\|wargear\|wargear-list\|wargear-auto\|buildings-list\|buildings-auto\|gamemaster\|classes\|memory\|log` | Switch the overlay page or UNITS / WARGEAR / BUILDINGS sub-tab |
| `theme KEY\|auto`, `scale VALUE` | Look |
| `overlay` | Overlay state: visible, frames, battle-live time, open dossier |

**Careful:** `autocast status`, `autoretreat status`, `autowargear status`, `autoresearch status` and `autounits status` run one real pass of the feature, which **sends** if that feature is enabled. For watching, use read-only commands (`player`, `units`, `buildings`, `enemy`, `wargear`, `research`, `production`, `autounits report`, `autocast scan`, `autowargear smart`, `overlay`, `log`) or `tools/watch.sh`.

## Overlay controls
- INSERT shows or hides the overlay, only while the game window has focus (key state is read, never simulated).
- UI scale 40–150% (SCALE row in the header, or `scale`), saved in `settings.ini`. Fonts are baked at the saved scale, so text is sharp after the next inject.
- The overlay swallows game input only while the mouse or keyboard is on an overlay window.

## Editing this codebase (lessons learned)
- **Patch with `tools/pyedit.py`**: `python -I tools/pyedit.py FILE <<'EOF'` with `@@@ OLD` / `@@@ NEW` / `@@@ END` blocks. The text is taken verbatim (no escaping of `\n`, `\t`, quotes or braces), each OLD must occur exactly once, it is all or nothing, and the file's line endings are kept. Inline Python patch strings broke several times this session on `\n`/`\t` escapes and quoting, and on whitespace differences in the search text. Re-read the exact lines (Read or `sed -n`) before writing an OLD block.
- **Windows output:** `dow4-inject` and PowerShell print CRLF. Pipe through `tr -d '\r'` before `grep`/`awk`/parsing (a `\r` broke arithmetic and Python one-liners). Windows Python does not see `/tmp/...`; use the scratchpad path (`C:/Users/estes/AppData/Local/Temp/claude/...`) or a relative path. Create test fixtures with the Write tool, not shell `printf`/`echo` (escapes get rewritten).
- **Don't guess game semantics from a pattern; verify against a known answer first.** Wrong guesses this session, each caught only by a live check:
  - Builders: every Ork infantry squad has `ConstructorSimulationData`, so it is not a builder marker. The designer `Tag+Role_*` tag (absent on Gretchin) is.
  - `Population.Balance` is **free** capacity, not used.
  - A recorded price of 0 (Boyz) is not the live price.
  - Zero income means "no economy" (missions), not "brake everything".
  - `OutcomeSystem._finishedResult` reads MatchVictory (0) while still Evaluating.
  - Offering an upgrade option does not mean its conditions are met (`ConditionsModel.IsValid`).
- **Render thread:** never call a function that may read game memory, walk snapshots or write files from `ui.rs`, even one that usually hits a cache (`gamemaster::context` did on a miss). Give the UI a cache-only getter (`context_cached`).
- **Generic struct keys** (`ValueTuple<…>` in a Dictionary) have Kind Unknown: resolve the layout through `field_get_type` → `class_from_type` (`stats::struct_fields`). `ReadWriteDictionary` wraps the real Dictionary in `Writable`.
- **Coordinating features:** pairwise claims and holds between features grew complicated quickly (units-first claim, listening-post hold). A single arbiter (`gamemaster.rs`) with grant tokens and a pure, unit-tested `decide` was simpler to reason about. New spending features should become GAMEMASTER proposers rather than add another hold.
- **The advisor** caught real bugs before they shipped this session: grants a switched-off feature would never send (stall), the profile bias cancelling under normalisation, the render-thread context call, exploration tilting units against wargear. Call it before arming anything and before declaring done.
- Patch scripts: put each search/replace string in a raw string, and never put three quotes inside one. In normal Python strings `\u{...}` and `\r` become escapes and corrupt Rust or Markdown. For small edits, prefer the Edit tool.
- Assert that each search string occurs exactly once before replacing. Never rerun a half-applied patch script; check what already landed first (one rerun applied edits twice).
- `cargo build --release` after every change; `cargo test --release -p dow4-reader` before injecting.
- `tools/dumpq.py` queries dump.cs: `python tools/dumpq.py runtime/dump.cs [--methods] [--grep REGEX] 'Class\.Regex'`. To find which class a dump.cs line belongs to: `awk 'NR<=N && /^(class|struct) /{c=$0} NR==N{print c}' runtime/dump.cs`.
- `dow4-disasm` prints only about 82 lines per call. For long methods, call it again with a later RVA (an address inside the method works), and grep for `call|cmp|ret|j[a-z]+ ` to see branches quickly. Look up `Class::Method` RVAs in dump.cs; nested or ambiguous names often fail, so pass the RVA.
- To read a List of inline structs (e.g. `ResourceCost`) by hand: `inspect` the List for `_items`, then `tools/readarr.py` prints each 8-byte slot; a `{int type, float amount}` slot reads as `0x<amount bits><type>` (e.g. `0x3f80000000000002` = pop 1.0). The script prints CRLF lines, so strip `\r` before parsing.
- `inspect` can't open the elements of a managed array (it prints `[len N]`). Use `python -I tools/readarr.py PID ARRAY_ADDR [MAX]` (read-only ReadProcessMemory) to list the element pointers, then `inspect` each one.
- Static fields of **inflated generic** classes (e.g. `AbstractSimulationData<UnitSimulationData>.DataByName`) are not reachable with `statics`; reach them in code via `il2cpp_class_get_parent` on the concrete class, then `class_full(parent)` and `static_base(parent)` (see `weapondata::data_by_name`).
- Python patch scripts: write them to a file (scratchpad) with raw strings and run `python script.py ROOT`. Heredoc Python with `"\\n"` inside non-raw strings failed twice. Every replacement asserts it matches exactly once.
- `tools/check.sh` (state and health, read-only), `tools/reinject.sh` (the whole inject protocol), `tools/pyedit.py` (exact-once multi-edit, verbatim text).
- `tools/watch.sh [OUTFILE]` (run in the background) takes 8 read-only samples over 2 minutes: responding, resources, every page's self-check line, auto-cast scan, overlay state, TrueString. Afterwards grep the reader log and the game's `Player.log` (`%USERPROFILE%\AppData\LocalLow\KingArt GmbH\DawnOfWar4\Player.log`) for the same window.

## Recipes

### Add a data view (a page, or a dossier section)
1. Find the data with the game's own code (`find`, `inspect`, `dict`, dump.cs, `dow4-disasm`). Write it down in `GAME_NOTES.md`.
2. Walk to it **by field name** from `Battle.Instance` on the worker (use the `Ctx`/`player.rs` helpers; resolve inflated generic classes with `class_full`). Add a self-check against the game's own key.
3. Build a snapshot struct on the worker and store it in `Shared` behind `Mutex<Option<Arc<…>>>`. Refresh only while it's visible.
4. Draw it in `ui.rs` from the snapshot only. Use theme colour functions (`theme::gold()` and friends) and `self.s(px)` for sizes.
5. Add a `dow4-inject` command that prints the same snapshot.

### Add an automation feature (anything that changes the game)
1. Find the game's player command for it, then read its **executor** with `dow4-disasm`: is it selection-scoped? (How selection, frames and the per-type action order interact, and why a select-act-restore sequence costs two frames and races with player clicks: GAME_NOTES "Selection, command frames and tick order". To name the `T` of a `PerformAll<T>` thunk or any shared generic, read its MethodInfo live: method+0x38 → rgctx[0] → Il2CppType, and match that against `klass+0x20` (`byval_arg`) of the dump.cs klass addresses; MethodInfo+0x18 is the name and +0x20 the klass.) Which action does it build, and what does the action's `Execute` do (all checks, in order)? Note anything that pays **before** the last check that can refuse (StartResearchAction pays before StartResearch). Also read the HUD view-model that sends the command: it may gate things the action doesn't (queue limits, `_isAbilityExecuting`, Last Stand).
2. Build the same action through its constructor, verified against the dump RVA. Give it **its own queue and `install_*` function** in `autocast.rs` (as `queue_upgrade` / `install_upgrade`, `queue_research` / `install_research`), so a resolve failure can never stop auto-cast or auto-retreat. `drain` takes every queue on the main thread.
3. Feature tick in its own module (`autowargear.rs` and `autoresearch.rs` are the templates):
   - skip rules that mirror the HUD;
   - at most **one send per pass**, and no send until the battle tick has advanced `MIN_SEND_GAP_TICKS` (30) since the last one (passes run on wall-clock, so this stops pile-ups while paused);
   - a `SENT` map with back-off (retry ~3 s, then 30 s × tries up to 2 min; never give up permanently);
   - rows that may not send (switch off / not armed) must not consume the pass's send slot (`allowed` / `bought` in autowargear.rs);
   - a reserve check against the base cost (skip zero entries and population);
   - `reset_for_new_battle`;
   - default off, persisted in `settings.ini` (worker settings writer **and** `shared.rs` loader **and** the per-faction profile tables `PROFILE_BOOLS` / `PROFILE_INTS` + `profile_bool` / `profile_int`).
4. UI section in the AUTO tab; a `dow4-inject` command with `status` (one real pass), `on`/`off`, and `test TARGET` (forced, refused if the target is selected); and a **read-only** report when the decision logic is non-trivial (`autowargear smart`). A compile-time `*_ARMED` constant is a good way to ship decision logic display-only first.
5. Test in stages (CLAUDE.md): dry run, idle baseline (two identical reads), one forced test on one unselected target with a before/after diff (name target, option and cost to the user first), and only then the switch, which is usually the user's call. Document in all three docs.

### Debug a game crash
1. `target\release\dow4-crash.exe "<newest crash dir>\crash.dmp"`: exception, faulting thread.
2. Read the stack at the end of the crash's `Player.log`. If `dow4_reader_*` frames are there, check the crashed copy's hash matches `target\release\dow4_reader.dll`.
3. `llvm-symbolizer --obj=target\release\dow4_reader.dll 0x180000000+<offset>` (the x64 symbolizer is under `VC\Tools\MSVC\*\bin\Hostx64\x64`). Use offset−1 for a return address.

## Patterns that already exist (reuse them)
- Pool lookup: own-id fast path, then a per-build index (`Ctx::pool_get`). Id decoding: index = low 23 bits, generation = id >> 23. This is verified on the unit pool only; damage-model-member ids did not decode that way and use the index fallback. Prefer an own-id field whenever the pooled class has one.
- Dictionary (free slots: next < -1 or hashCode < 0), MultiDictionary and ConcurrentDictionary walkers are verified on live data. `units::hashset_ints` handles the Mono and .NET Core layouts but has only read an empty set; it's unused now, so verify it on real data before relying on it.
- `LINKED`: a generic scan of every battle system for entity-keyed maps (field name contains `entityIdTo` / `ByEntityId` / `ForEntity`).
- Per-battle reset: worker detects a `Battle.Instance` change and calls each feature's `reset_for_new_battle`.
- `dossier::Ctx` is crate-visible (`Ctx::new(sh, api, ix)`): cached layouts, `obj`/`int`/`f32`/`string`, `array_refs`, `list_refs`, `list_ints`, `pool_get` (own-id or decoded), `dict_get`. Use `player::dict_entries` to walk a whole dictionary once per pass instead of `dict_get` in a loop (that one is a linear scan per call).
- Data registries: `weapondata::data_by_name(sh, "Full.Class.Name")` returns identifier -> object for any `AbstractSimulationData<T>` (BattleLib simulation data) or `AbstractScriptableData<T>` (Unity-side `KingArt.Data.*`, which holds UI/HUD data such as `UIBalancingData`).
- Match kind: `matchkind::read` (handler class plus human operators) and `matchkind::track` classify stats, recordings and learning tracks. Statistics include all slots throughout a match. Handler type and human-operator count are diagnostics, not feature requirements.
- Enemy-facing data goes through `enemy::build_snapshot`, which validates the relationship table and slot IDs. Units carry live armour, tag, invulnerable save and `is_hero`.
- Inline structs in lists and arrays: field offsets in the element class include the object header; subtract `ix.layout.object_header` (see `research.rs`, `wargear::base_cost`).

## Session protocol (what worked)
- **Start:** read STATUS, then `bash tools/check.sh`. It is read-only and covers the process, reader, battle and faction, the active profile (`settings.ini`, which resumes on inject), the user's last overlay toggles, health and GAMEMASTER.
- **Inject:** tell the user what resumes (the `settings.ini` line), then `bash tools/reinject.sh` (`--dry` stops before eject: build, warnings and tests gate plus the resume line, safe mid-match). It builds and refuses on warnings, runs all tests, ejects, injects, runs the health part of `check.sh`, and cleans. Batch changes: test logic with unit tests (pure functions such as `gamemaster::decide`, `posture`, `map::cluster`, `gmfit`) and read-only reports **before** injecting, so one inject carries a finished change.
- **After an inject:** regression on anything touched (`units`, `autocast scan`, `gm report`, `map`, …). The `check.sh` panic grep is `PANIC|panicked[^=]|threw`: plain `panicked` also matches the heartbeat's `panicked=false`.
- **Waiting for a game event** (a requisition point captured, a match end): run a read-only poll loop with `run_in_background` (`until …; do sleep 10; done`). Foreground `sleep` over a few seconds is blocked.
- **Writes:** say what was done to the match (target, option, cost, before/after) in the final message.
- **The advisor** caught several real bugs (unsendable rows stealing the send slot, wall-clock pacing, pay-before-start). Call it before arming anything that spends.

## Handler checks (2026-12-05)

Feature ticks and enemy snapshots do not restrict handler type or human count. The queue drain has no handler-class guard. The hook resolves Battle.Instance._commandHandler, reads its actual class through class_full, and hooks that class's Update(Single, Boolean) after checking its own metadata RVA. Battle changes disable the active hook and retain each registration's original trampoline for delayed callbacks. A local operator must exist. No compatibility claim has been verified in-game. Recorder samples include all statistics; `withheld:false` is retained in JSON for compatibility.
