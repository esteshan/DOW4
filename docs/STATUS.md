# Status and open items

Read this at the start of a session. "Verified" means checked programmatically in a live match. Anything under "Unverified" has not been proven, so don't build on it as if it had been. Update this file whenever something is verified or added. History of how things were tested is kept short here; details of game internals live in `GAME_NOTES.md`.

## Current state (end of session 2026-12-06, ~02:10Z)

- **Start every session with `bash tools/check.sh`.** It is read-only and prints the game, reader, battle, active profile, the user's overlay toggles, health and GAMEMASTER state in one go. **Inject with `bash tools/reinject.sh`**: build (refuses warnings), tests, the settings that resume, eject/inject, health checks, clean. `--dry` was run successfully (build, warnings gate, 16 tests, resume line); **the eject/inject half has not run end to end yet**, so watch its first real use. Patch code with `tools/pyedit.py` (see ARCHITECTURE "Editing this codebase").
- **Faction:** the user plays **Adeptus Mechanicus** now (Ork until 2026-12-06 ~00:58Z), mostly campaign missions, which are the test ground before skirmish (the user's rule).
  - Per-faction profiles: `runtime/profiles/<Faction>.ini`, with `profile=<Faction>` in `settings.ini`. On a battle with another faction the worker saves the active profile and loads that faction's (`Shared::switch_profile`); a never-played faction starts with automation off.
  - The Ork setup is in `profiles/Ork.ini`: everything on, retreat 15%, reserves 0/0.
- **Loaded:** inject #19 of the session. **Everything is on in the AdM profile** (the user's request): auto-cast + reinforce, auto-retreat **10%** (the user's value; they change it often), auto-wargear (all kinds + smart), auto-research, unit purchase, GAMEMASTER coordinator `gm=1`, learning `gm_learn=1`, recorder `gm_record=1`. Reserves are all 0/0 (we set AdM's from the starting 300/100, which starved wargear).
- **Built, not loaded:** the MAP fight line no longer prints "0 from our" when we have no base buildings. It loads with the next inject.
- **Learning data so far** (`runtime/gm/`): two AdM mission wins (c02m01 TheSignal, split across files 29941987 and 29941990, of which only the second has mode fields; c02m02 ForwardBaseFabrication, 29942013) plus the current c02m03. `model.txt` holds 4 unit values (c02m02: Skitarii Rangers ×1.25 n 15, Datasmith ×0.97 n 29), 22 priors and 1 profile record. The Ork win (29941931) predates the mode fields and is skipped.
- **First armed GAMEMASTER run** (c02m02, 01:39Z): within 5 s it granted listening-post upgrade1, then upgrade2 (both started); then Sicarian/Ranger/Vanguard extra models and the Datasmith protocol, one grant per ~4.4 s, req 343 → 9. Seven `Conditions failed` refusals (nothing paid) led to the conditions gate; after it, 0 refusals, and Sicarian moremodels was bought automatically once its research finished. Production sat idle ~6 min behind the wargear backlog (BEHIND/EMERGENCY now relax that).
- **Not budgeted by GAMEMASTER:** research (its HUD `_lockInScenario` gate is not copied either) and auto-reinforce (game-side).
- **Battle checks:** automation and ENEMY snapshots have no handler-type or human-count requirement. Data validity, per-feature permissions, reserves and pacing still apply.
- **The user toggles features themselves** in the overlay, often within seconds. `tools/check.sh` shows the last toggles. Re-read `settings.ini` before every inject and before assuming a feature's state.
- **Every inject re-shows the overlay** (the user hides it again with INSERT). Batch changes: this session needed 19 injects, several of them for small follow-up fixes that a dry run or unit test would have caught first.

## Feature map

| Page / feature | Command | Verified | Main gaps |
|---|---|---|---|
| PLAYER | `player` | name, slot, team, faction, resources (self-check) | values never compared with the HUD |
| UNITS > LIST | `units`, `unit ID\|NAME [open]` | pool self-check; health; attached; retreating; COMMANDER flag (Warboss only) | health % vs HUD; bunker state never seen with a garrison |
| UNITS > AUTO: auto-cast all | `autocast …` | single-unit test; running all session | newly produced unit or upgrade-added ability not observed |
| UNITS > AUTO: auto-retreat | `autoretreat …` | forced test, plus real threshold retreats in combat (dozens) | whether squads reach the retreat point |
| BUILDINGS > LIST | `buildings` | structure self-check; health; phase; invulnerable flag poles and power nodes | the "producing" and "upgrading" labels have never read true; construction % unseen |
| BUILDINGS > AUTO: auto-research | `research`, `autoresearch …` | staged test (one 0-cost research); the user turned it on and it ran (researched 4 → 8 in 2 min) | price of Waaagh-costed research unresolved (Waaagh may be a threshold); HUD `_waaaghCostLock` / `_lockInScenario` not copied; never queues |
| BUILDINGS > AUTO: AUTO-SMART-UNIT-PURCHASE | `production`, `autounits report\|status\|on\|off\|reserve req\|power N\|test EID OPTIONID` | production walker self-checks (13/13 producers, 56/56 options, progress option+identifier+producer 3/3); idle baseline; two forced tests (Choppa Boyz at production1: on build 3 it paid req 0/power 0/pop 1 and landed; on the final send path it entered production and a fresh full-health squad appeared); unit armour-tag self-check 22/22; role-tag exclusion of Gretchin; income read (net 816/min) | On for Ork (33 automatic starts in ~4 min) and AdM; with `gm` on it builds only what GAMEMASTER grants (its own saving claim steps aside). The scenario gate `BattleSlot.<IsProductionDisabled>` exists and read false live; never seen firing. Prices come from the cheapest-paid cache (a recorded 0 falls back to base). HUD button state not copied |
| ENEMY | `enemy` | enemy slots by the game's `IsEnemy`; relationship self-check | multi-enemy or human enemy untried. The battle check rejection was **seen** on 2026-12-06 ~02:46Z (`RemoteCommandHandler`). The same output printed `self-check FAILED … over 0 slots`; that comes with the refusal (no slots walked), not a decoding fault, but it wasn't checked in code |
| WARGEAR > LIST | `wargear` | record, installed and option-name self-checks; known answers from dossiers | page layout and options tooltip not seen by the user |
| WARGEAR > AUTO: auto-buy | `autowargear …` | staged test (burna, nob); the user turned it on; hundreds of buys; buildings kind live (power generators, listening posts) | Double/Managed slot types skipped; Last Stand gate not copied; refused slots retry at 3 s, then 30 s up to 2 min |
| WARGEAR > AUTO: listening posts first, power last | `autowargear posts` (read-only report) | Verified:<br>• data report: all four posts produce req 2.1667/s plus dominion 0.1/s, each has upgrade1 → upgrade2 (ReplaceStructure to `_s2`/…) reaching 4.33/s, and every upgrade is buyable;<br>• choice: Ork post (own-faction tie-break);<br>• forced test: Ork post on requisition point 371 (100 req, 10 power) spawned `bdg_ork_listeningpost_s1` entity 1571, finished at 3000 HP, its slot offers upgrade1;<br>• armed: the next pass built a post on point 368 automatically and started upgrade1 on 1571 | power-last and the holds have not been seen holding anything yet (no post was waiting for money); how much the upgrades raise taxed income is unmeasured |
| WARGEAR > AUTO: smart wargear | `autowargear smart` (read-only report), `autowargear smart on\|off` | registries and self-checks; HUD-rating scores; "too close" refusal; commander skip | **no smart purchase has happened yet**; tag 2 counted as HUD "light infantry" (assumption) |
| GAMEMASTER (design: `docs/superpowers/specs/2026-12-05-gamemaster-design.md`) | `page gamemaster`, `stats`, `gm history\|report\|model\|on\|off\|learn on\|off\|record on\|off`, `gm fit` (out of process) | phases 0–1 live:<br>• `stats` decodes per-identifier Produced/Lost for every slot (Meganobz 33/20, consistent with 23/16 earlier), per-slot totals (ResSpent per resource, DamageDealt), army-rating graphs (4 slots), outcome state;<br>• the recorder writes `runtime/gm/<startmin>_<faction>_vs_<enemies>.jsonl` (match line plus a sample every 10 s) and survives re-inject | Verified:<br>• the full learning loop in an AdM campaign mission (01:27Z): win recorded → `gm fit` spawned → model reloaded with 7 enemy-mix priors on track `mission:DesertWasteland_DesertIndustries_c02m01_TheSignal` (no unit values: that mission has no production);<br>• `decide` has 5 unit tests: the bare-Meganobz acceptance case picks wargear; posts are saved for; a post with no income falls through; the saving timeout falls back to an item ≥ 75%; power is last;<br>• outcome at a real match end (win, 2026-12-06 00:49Z: result 0, type 1 OutcomeFulfilled, winning [1], losing [2]);<br>• coordinator watch-only in an AdM campaign mission: posture, proposals; picked Sicarian +2 models (gain 197 per 80 effective cost); armed build loaded, `gm` switch off;<br>• fitter: 4 unit tests (own-slot units only, relative survival with win/loss factor, shrinkage and clamp, missions skipped); on real logs it skipped both files (Ork win recorded before the skirmish flag existed; AdM is a campaign mission);<br>• model loads in game and the match context is detected (`gm model`). | Armed and on since 01:39Z (see "First armed GAMEMASTER run" above). Not yet seen: learned values actually reordering a choice (the c02m02 values apply only when that mission is replayed); Thompson profile picks with win data; the look-ahead mix changing a pick; a loss or quit outcome; EMERGENCY/AHEAD/EVEN posture. The recorder's tick-gap continuation is loaded but untested across a re-inject |
| MAP (side nav) | `map`, `page map` | Live (AdM mission c02m03, 02:02Z): 8 of our squads, 22 enemy squads, 24 enemy buildings; one fight found (2 ours vs 1 enemy, our Sicarians at 11% and hit); GM posture read it ("BEHIND … 2/8 squads fighting, 1 fight zone"). `cluster` has 2 unit tests | **drawing never seen by the user**; north-up orientation (larger y = up) is our assumption; "enemies at our base" not yet seen live (no base in that mission) |
| Overlay | `page …`, `overlay`, `theme`, `scale` | nav and sub-tabs via command; checkbox clicks confirmed (the user ticked auto-buy, smart and auto-research) | layouts of the newer pages never reviewed by the user |

### Smart wargear: how it decides (2026-12-05)
- **Scope:** free multi-choice slots on non-commander units (commanders are the user's), with only the options the game shows.
- **Score:** each option's change to the game's HUD damage rating (`UIBalancingData` of the replacement model/vehicle minus the current one, plus `UpgradeData.VisualBalancingModifiers`), per HUD class (light inf / heavy inf / vehicle / structure), weighted by the enemy's HP share per class.
- **Buys only if all hold:**
  - the best option is not locked (a locked best means wait);
  - it beats the runner-up by 5% and is above 0;
  - it won 3 passes in a row spanning ≥ 6 s of battle time;
  - the enemy has ≥ 2000 HP on the field;
  - kind switches, reserve, pacing and back-off allow it, as for auto-buy.
- **Never replaces** installed wargear.
- **Seen:**
  - Meganob Kombi-Skorcha [124/98/72/53] vs Kombi-Rokkit [100/100/102/53].
  - vs 100% infantry: 123.5 vs 100.5, so it would buy Skorcha.
  - vs 39/33/28% inf/heavy/vehicle: 101.5 vs 100.7, so "too close (yours)", and a forced test refused.
- **Known limits:**
  - no armour values, range or research in the score;
  - model swaps have an empty `AffectedModelIdentifiers`, so "beats current" can't be checked for them (ranking is unaffected);
  - the tag → HUD class mapping is our assumption (tags 1–2 light, 3/7/8 heavy, 4–6 vehicle, 9 structure);
  - `SMART_ARMED` in `autowargear.rs` turns sending off in one line.
- **Earlier DPS-formula attempt:** still printed as "dps-model (diagnostic)" in the report. It was wrong for flamers, rockets and vehicles (see GAME_NOTES), so don't revive it without modelling each weapon extension.

### GAMEMASTER: how it decides and learns (2026-12-06)
- **Coordinator** (`gamemaster.rs`): every 2 s while on, or while its page is shown.
  - **Proposals** come from the AUTO-SMART-UNIT-PURCHASE rows (candidates) and the auto-wargear rows (candidates, with `prio`).
  - **Tiers:** 0 posts, 1 units and wargear on one scale, 2 power generators.
  - **Scale:** wargear gain = Δ`autounits::strength` of the squad (+models via `AddModelToUnit`/`AddDefaultModelToUnit` ratings and `_maxHealth`; weapon swaps via `option_rating`) per req + P × power. Units use their strength per cost including 5 min of upkeep.
  - **Backlog guard:** no new squad while worthwhile wargear costs more than its requisition.
  - **Affordability** includes the owning feature's reserve.
  - **Saving** happens only for requisition/power that has income: 45 s, then a 30 s cool-off with the best affordable item ≥ 75% of the pick.
  - **Grant tokens** (`permits`): while the `gm` switch is on (`GM_ARMED` true), features send only the granted purchase. Unit claims step aside. Off = features as before. Research and reinforce are not budgeted.
- **Game conditions per option:** auto-wargear reads the game's own check (`EntityUpgrades.UpgradeOptionIdToConditionId` → `ConditionSystem._activeConditions` → `ConditionsModel.IsValid`). Options that fail it show "game conditions not met (waiting)" and are never proposed or sent.
  - Before: 7 `Conditions failed` refusals for AdM moremodels in ~1 min (nothing paid). After: 0 in 45 s.
  - Known answer: Sicarian moremodels flagged. Auto-research then researched `res_adm_moremodels_sicarian_upgrade1`; the flag flipped to met and squad 245's moremodels was bought automatically. moremodels2 is still not met.
  - `ConditionSystem.IsConditionValid` (RVA 0x3270BD0) only returns `ConditionsModel.IsValid` (+0x18), so our read is exactly the game's check, kept current by the simulation.
- **Other live checks (01:45Z):**
  - `BattleSlot.<IsProductionDisabled>` resolves and reads false in this building mission;
  - Datasmith `protocolswitch` ended Installed on both Datasmiths (no repeat buys);
  - with everything on, `gm report` / `autounits report` take the same ~250 ms round trip as `overlay`;
  - auto-retreat passes take 14 ms for 19 squads.
- **Posture (live, 2026-12-06):** `posture(&Live)` is pure and unit-tested. It reads every pass:
  - army ratings, ours vs the strongest enemy (the game's army graph);
  - buildings hit in the last 10 s (`DamageModel._latestDamageTakenTick`; HQ separately; invulnerable ones skipped);
  - squads hit in the last 5 s.

  | Posture | When | Effect |
  |---|---|---|
  | EMERGENCY | HQ hit, or ≥ 2 buildings hit while behind | units ×1.5, buildings ×0.5, no saving, no backlog guard |
  | BEHIND | ratio < 0.8, or ≥ half the squads fighting while < 1 | units ×1.25, wargear ×1.1, buildings ×0.7 |
  | AHEAD | ratio ≥ 1.25 and no building hit | units ×0.85, buildings ×1.3 |
  | EVEN | otherwise | ×1 |

  - plus **positions** (MAP snapshot, ~1 s): ≥ 3 enemy squads within 90 of our HQ/production buildings while not far ahead is EMERGENCY (early warning, before damage). The fight-zone count is shown in the reason.

  Weights apply to tier 1 only (posts first, power last unchanged). The posture is recorded in every sample. Seen live: BEHIND with a fight zone (inject #19, 02:02Z).
- **First learned unit values** (AdM, `mission:…c02m02_ForwardBaseFabrication` vs Ork, a win): Skitarii Rangers ×1.25 (n 15), Datasmith ×0.97 (n 29).
- **Guards against stalls:**
  - proposals come only from features whose own switches would send them, from rows of their latest pass (≤ 114 ticks old);
  - a granted unit is built directly by the unit purchase (`granted_key`);
  - a grant still pending after 10 s steps aside for 60 s;
  - an unaffordable, unsaveable pick falls through to later tiers;
  - learned unit values are normalised to a mean of 1 among unit proposals, so exploration only reorders units and never tilts against wargear.
- **Learning tracks** (the user's rule, 2026-12-06): `skirmish`, or `mission:<scenario identifier>` per mission. They are never mixed; missions are the test ground before skirmish. The profile drawn for a battle is kept in `runtime/gm/ctx.txt` across re-injects. Profiles are credited only for matches where GAMEMASTER was in control for at least half the samples.
- **Learning** (`gm_learn` default on):
  - **Recorder** samples carry `profile`, `learn`, `gm`; the header carries `scenario`, `scenario_modes`, `skirmish`, `mission_type`.
  - **After a recorded outcome** the reader spawns `dow4-inject gm fit` (no window). It writes `runtime/gm/model.txt`, which the reader reloads (mtime check every 30 s).
  - **Unit value:** survival per type relative to the match's army (lost/produced from the game's statistics), ×1.1 win / ×0.9 loss, shrinkage (n x + 6)/(n + 6) clamped 0.6–1.6. Per enemy line-up when n ≥ 3, else over all line-ups. In game it gets an **exploration bonus 0.25/√(n+1)**, so untried units are tried and the choice converges.
  - **Enemy mix prior** by minute: used when fewer than 2000 enemy HP are seen, else 30% of the mix expected 2 minutes ahead.
  - **Strategy profile:** balanced ×1.0, quality ×0.8, swarm ×1.25 on unit scores. Picked per battle by Thompson sampling on wins/losses per line-up.

### Listening posts first, power last (the user's order, 2026-12-05)
- **Order of auto-wargear purchases:** 0 listening posts, then 1 everything else, then 2 power generators.
  - Listening posts means building one on an empty requisition point (`bdg_com_requisition_*`, slot tag `listeningpost`) and upgrading a post.
  - Power generators are slot tags `upg_powergenerator*` on `*powernode*`.
- **Holds:** a lower priority keeps the price of every higher-priority purchase that is waiting, whether for money or for the pass's single send.
  - Listening posts add up; other wargear holds only its first. Power keeps both.
  - A hold applies only when requisition/power is all that is missing.
  - Listening posts ignore the unit-purchase claim, and AUTO-SMART-UNIT-PURCHASE keeps the listening-post hold (`lp_hold`, published only while auto-buy and its buildings kind are on).
- **Which post:** the requisition point offers all four factions' posts (all Visible). `resourcepoints::best_post` ranks them by:
  1. requisition income reachable through upgrades we can buy (not Hidden in our pool);
  2. our own faction on a tie;
  3. the number of such upgrades;
  4. effective HP (HP / (1 − 0.08 × armour));
  5. the cheapest.

  It is decided once per option set.
- **Consequences to remember:**
  - units and other wargear wait while posts are placed and upgraded;
  - "power last" delays generators even when power is short;
  - more requisition income may land in the higher tax brackets (the playbook's 66% bracket above 800/min is unverified).

### Smart unit purchase: how it decides (2026-12-05)
> **With GAMEMASTER on (`gm=1`), the coordinator decides what to buy.** The unit purchase builds only the granted unit, and the units-first saving claim and listening-post hold below step aside. Everything below applies only with `gm` off.

- **Priority (the user asked for competitive practice):** units first, wargear from what is left, research untouched (it is free). Basis:
  - "an empty queue is income you're not using";
  - spend banked resources on reinforcements and wargear;
  - "spend, don't bank";
  - upkeep is charged per squad;
  - reinforcing is cheaper than a new unit.

  Sources: [allthings.how resources](https://allthings.how/dawn-of-war-4-resources/), [metabot beginner tips](https://metabot.gg/en/dawn-of-war-4/guides/beginner-tips), [metabot mechanics](https://metabot.gg/en/dawn-of-war-4/mechanics), [magicgameworld economy](https://www.magicgameworld.com/?p=152713), and `META_PLAYBOOK.md` ("converting excess income immediately into units and wargear"). None gives a numeric split; the coupling below is our call.
- **Coupling:** when the best unit is short on **requisition or power**, a saving claim (its price plus the unit reserve) is published. Auto-wargear, plain and smart, then keeps that much (`held for … (units first)`). The rules:
  - the claim exists only while the switch is on and the pick is sendable;
  - if the best unit is short on something else (Waaagh) or is in cool-off, an affordable unit scoring at least 75% of the best is built instead, and nothing is held;
  - auto-wargear ignores a claim older than ~6 s;
  - saving without building lasts at most 45 s in total, across picks. After that there is no claim for 30 s, and the best affordable unit is built;
  - a `test` or `report` never touches the claim;
  - auto-reinforce (auto-cast) still spends ahead of both.
- **Income brake:** no new squad if its requisition upkeep would push the game's net requisition income (`_lastIncomePerSecond`, after tax and upkeep) below 180/min. In the test match: 1530/min gross, ~800/min net.
- **Population:** `Population.Balance` is **free** capacity (see GAME_NOTES); a unit needs `PopulationCost` ≤ Balance.
- **Builds:** one unit per idle, finished producer: no production entry and no un-landed send of ours. It never queues, at most one start per pass, and keeps a 30-tick gap. Back-off is 3 s, then 30 s per try up to 2 min.
- **Score** = sqrt(offense × toughness) / cost:
  - offense: the unit's HUD ratings (light inf / heavy inf / vehicle) × enemy HP share per class × gap boost m = clamp(enemy share / our damage share, 0.5, 3);
  - toughness: max HP (models/vehicles `_maxHealth` × amount) × defence = clamp(mean enemy rating / enemy rating vs the unit's class, 0.5, 2);
  - cost: req + P × power + 5 min × upkeep, with P = (req + 300) / (power + 90), clamped to 0.25..6. P is bank-relative, so floating power is cheap.
  - price: the cheapest price the game recorded for that unit type (`_cheapestCostCache`), else the base `BuildCosts`. Discounts show there: Beast Snaggas, Squighogs, Flash Gitz, Mekboy and Wurrboy at −25%. A recorded price of 0 req and 0 power (Boyz) is not trusted, so the base cost is used.

  Under 2000 enemy HP seen, a balanced 1/3 mix is assumed.
- **Skipped:**
  - commanders (`IsHeroUnit`, yours);
  - limited units;
  - units without a designer `Tag+Role_*` (Gretchin, support);
  - spawns-building options, locked or hidden options;
  - population overflow;
  - units without ratings.
- **Seen (Ork vs Mechanicus, enemy 50% vehicles by HP, enemy damage only 20% vs vehicles):** the pick was the Deff Dread (180) ahead of Gorkanaut (158), Beast Snaggas (156) and Flash Gitz (149). Gretchin scored 181 on paper before the role-tag rule.
- **Known limits:**
  - prices are the cheapest ever recorded, not live. If the live price is higher, the game refuses without paying and the 30 s back-off applies;
  - no range, armour/AP, speed or abilities;
  - the scenario production ban is copied from `BattleSlot.<IsProductionDisabled>` (same source as the HUD's `productionDisabledByScenarioConfig`); the HUD's `CanCurrentlyStartProductionFromCurrentButtonState` button state is not copied;
  - the assumption constants are in `autounits.rs`. `ARMED` turns automatic sends off in one line.

## Unverified / open items
- Match-kind classification and separate learning tracks remain. Statistics include all slots, and the recorder keeps the existing `withheld` field as `false` for compatibility.
- **Selection-scoped commands through the command stream (2026-12-06Z, read-only; nothing built):** the GAME_NOTES section "Selection, command frames and tick order" holds the static findings: selection changes only by `SelectAction`; each frame ends with the TickCommand; actions run in type order (Select #2, UseAbility #57, Toggle about #160); `UseAbilityAction` copies the selection while Toggle keeps the live list; commands requested while paused are dropped; the selection race and the cost of 7 recorded commands per action. Still unverified:
  - which overload the HUD retreat button sends, and whether its action equals our direct 6-argument constructor;
  - the per-entity filter inside Toggle's loop;
  - the callers of `set_MainSelection` (shared RVA);
  - whether `UpdateLocal` emits more than one frame per Update;
  - the callees of `UseAbilityAction` (`OrderSystem`, `BehaviourSystem`).
  - The conversion is **not** built. Handler-type and human-count restrictions have since been removed at the user's request. A networked skirmish (ScenarioType 11, `RemoteCommandHandler`) was seen live: every **sending** feature and the ENEMY snapshot reported paused, and the log shows no send.
- **Overlay tab review (2026-12-06 ~03:05–03:21Z, networked 6P Ork skirmish, `RemoteCommandHandler`), each tab checked through its command:**
  - PLAYER: Population now shows **used / limit** (Balance is free capacity); `player` prints `(N used)`; live 21 used = 3 Meganob squads × 7. An empty `<SubFactionId>` (null live, `<AvailableSubFactions>` set) shows "none chosen".
  - UNITS: list and dossier self-checks ok; `unit` accepts an entity id (verified: `unit 3046` -> unit 35).
  - BUILDINGS: list (64/64 map structures), production (14/14, 68/68, 2/2), research (10/10, 11/11) ok; invulnerable flag poles / power nodes show "invuln." on the page.
  - ENEMY: earlier builds refused this match; the text now prints "self-check not run (snapshot refused)" instead of a FAILED line built from default fields.
  - WARGEAR: 54/54 records, 3/3 installed, 11/11 option names; 4 entities was correct (3 squads + the power node; HQ/production carry research, not wargear slots).
  - GAMEMASTER: `gm model` said "no battle" whenever the enemy snapshot was refused, and the page could show the **previous battle's** context. Now a stale context is cleared, the page shows only this battle's, and both say why there is none.
  - MAP: a dying own squad (0 health, still active briefly) was drawn and made a "1 ours vs 0 enemy" fight zone: own units now use the enemy rule (health > 0); invulnerable buildings carry no health value.
  - CLASSES, LOG: ok (TrueString known answer; the 67 log matches for PANIC/panicked/threw were all `panicked=false` heartbeats).
  - MEMORY: new `hex ADDR [BYTES]` command (known answer: the first 8 bytes of `Battle.Instance` == `KingArt.BattleLib.Battle` klass 0x31550370; an unreadable address prints `??`).
  - Not checked (needs the screen): how these pages look.
- **Needs the user's eyes:**
  - the MAP drawing and its orientation (north up = larger y is our assumption), and whether fight circles sit on the fighting;
  - the GAMEMASTER page, BUILDINGS > AUTO and the WARGEAR pages;
  - HUD comparisons: health %, resources, smart ratings against tooltips.
- **Built but not yet seen live:**
  - EMERGENCY (HQ/buildings hit, or ≥ 3 enemy squads at our base), AHEAD and EVEN postures (only BEHIND has been seen);
  - learning applied: learned unit values reordering, the 2-minute look-ahead, Thompson profiles with data. Replay a mission that has data (c02m02 ForwardBaseFabrication) to see it;
  - a loss and a quit outcome;
  - the scenario production gate firing (it reads false in building missions).
- **GAMEMASTER gaps:**
  - auto-reinforce is not budgeted (idea: switch reinforce off when BEHIND, as the guides advise);
  - upgrade value counts only damage and HP: armour, range, speed and abilities are 0, and building upgrades without a damage value queue;
  - the backlog guard idled production ~6 min once (BEHIND/EMERGENCY now relax it; tune if needed);
  - positions are used only for posture: no per-fight counters, no "produce nearer the front".
- **Unit price:** the live price is `BuildCosts` × a stat multiplier; we use the cheapest-paid cache. Why Boyz were free once is unknown.
- **Waaagh:** spent or only a threshold? Read the balance right before and after a Waaagh-costed purchase.
- **`ProductionOptionLockedReason`** literal values are not decoded (shown raw, e.g. `locked(1)`).
- **Max health oddity:** one squad's max read 12,000 while its members' FullHealth summed to 6,000.
- **Pool id decoding** (index = low 23 bits, generation >> 23) is proven on the unit, upgrade-record, structure, production and research paths; damage-model members use the scan fallback.
- **Crash fix:** no battle teardown has been confirmed with the overlay visible at that moment.
- **`hashset_ints`** (Mono layout) has only read an empty set; unused.

## Next steps / ideas the user may ask for
- **GAMEMASTER:** reinforce control by posture; armour/range/ability value for upgrades; per-fight counters from MAP; read the live unit price.
- **Smart wargear:** armour and range in the score; a "replace" mode for installed wargear (`ReplaceUpgradeCommand` / `ReplaceUpgradeAction` exist; read the executor first).
- **Tooling:** port `tools/dumpq.py` to Rust (`dow4-disasm` already parses dump.cs); raise `dow4-disasm`'s ~82-line output limit or add `--len`; a `datanames REGEX` command listing `DataByName` identifiers (structures, units, upgrades) would have saved several inspect chains.

## User-requested restriction removal (2026-12-05)

Removed handler/human-count checks from all five automation features, the main-thread queue drain, enemy snapshots and statistics filtering. Related wording and obsolete patch material were removed. The hook now resolves the live handler class and verifies its Update RVA; support for other handlers remains unverified in-game. No injection or live action was performed for this change.

Validation: `cargo build --release` succeeded without warnings; `cargo test --release` passed 19 tests (14 reader, 5 injector). A final search found no requested wording in project/runtime text outside dependency and build directories. The new DLL was not injected.

## Live handler hook (2026-12-05)

The hook follows Battle.Instance -> _commandHandler -> actual class, resolves Update(Single, Boolean), and checks that class's metadata RVA. Reset disables the active hook, retains stable per-target originals, clears all queued actions and permits fresh resolution on the next install. Automation features and enemy snapshots require a local operator, retaining the existing battle and slot checks. Action construction and all send functions are byte-for-byte unchanged.

A synthetic MinHook lifecycle regression test reproduced the pre-change reset bug. The user then said "dont do any testing"; no further test runs or mission/network tests were performed, and the build was not injected. Release compilation succeeded. The added regression test has not been rerun after the fix.
