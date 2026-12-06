# GAMEMASTER design (2026-12-05)

> **Status at the end of 2026-12-06:** phases 0–6 are built and loaded. Changes from this design:
> - **Learning tracks:** `skirmish` and `mission:<scenario>`. The user asked to learn from missions too, kept separate. The non-goal "missions" below is superseded.
> - **Posture is live and weights decisions:** EMERGENCY / BEHIND / EVEN / AHEAD from army ratings, buildings hit, squads fighting, and enemy squads at our base from the MAP snapshot.
> - **Option conditions:** the game's `ConditionsModel.IsValid` gates proposals.
>
> Current behaviour and what is verified live are in `docs/STATUS.md` ("GAMEMASTER: how it decides and learns").

## Intent
The user wants a GAMEMASTER tab that coordinates every automation so we win, especially by countering the enemy. It must keep learning from matches until it plays optimally. The user delegated the "how" ("do what you think is best as long as it learns until it finds the most optimal") and allowed a database if needed.

## Goals
- **One coordinator** owns spending across auto-buy (wargear, posts, generators), unit purchase and research:
  - one budget;
  - one purchase per pass;
  - a reason shown for every decision.
- **Countering:** buy what beats the enemy's current and expected composition.
- **Learning that converges:**
  - it measures what worked against each enemy faction and AI difficulty;
  - it explores under-tested choices, less as evidence grows, so it ends up at the best known play instead of its first guess.
- **Everything visible:** the GAMEMASTER page and `dow4-inject gm …` show posture, the decision, alternatives, the learned table and match history.

## Non-goals
- Giving move or attack orders: those are new action types, unresearched, and have a large blast radius.
- Learning from missions or scenarios (skirmish only; scenario recorded and excluded).

## Anti-goals (failure even if it "works")
- Learned values that gate purchases or bypass the income brake or population check.
- Data loss or a corrupted store on eject or crash.
- Counting abandoned matches as losses.
- Silently changing what the user set:
  - the user's order stays hard: **listening posts first, power generators last**;
  - commander wargear and limited or commander units stay the user's.

## Constraints (CLAUDE.md)
- Worker thread only for IL2CPP and file I/O.
- Writes only through the existing action queues.
- Automation defaults to off and is persisted in `settings.ini`.
- Staged testing for anything that spends.
- Self-checks against the game's own data.
- Rust.

## Signals (verified live 2026-12-05 unless marked)
- **`Battle._statisticSystem` (+0x158):**
  - `_stringStatisticData` (ReadWriteDictionary → `Writable` Dictionary<(StatisticType, BattleSlotId, string), float>): EntityProduced and EntityLost **per unit identifier, per slot, for all slots**. Known answer: Meganobz produced 23 == log, lost 16.
  - `_statisticData` (… (StatisticType, BattleSlotId, int) → float): per-slot totals. The int is EntityType or ResourceType (dump; meaning per type unverified), e.g. DamageDealt per slot, ResourceEarn and ResourceSpent per resource.
  - `_unitsKilledByType` (base identifier → kills, not split by killer).
  - `_armyRatingChangeGraphValue` (slot → [(tick, rating)]) and `_resourceChangeGraphValue` (unverified layout).
- **Outcome:** `Battle._outcomeSystem` (+0x90): `_winningTeams`, `_losingTeams`, `_finishedResult` (MatchVictory / TeamLost / Draw), `_finishedTypeOnWin` (incl. PlayerQuit / PlayerSurrendered). From the dump; unverified at a real match end.
- **Already read:**
  - enemy units with live HP and armour tag;
  - our units, production options, costs and upkeep, `_lastIncomePerSecond`;
  - HUD ratings, designer role tags;
  - wargear slots, research, post data;
  - AI difficulty `AIOperatorConfig.<AIDifficulty>` (dump only).

## Approaches considered
| | Approach | Trade-off | Picked |
|---|---|---|---|
| A | In-game append-only JSONL recorder plus a small `model.json`; fitting out of process (`dow4-inject gm fit`); SQLite optional there later | Crash and eject safe (loses at most one line); no locks or C build in the DLL; fitting unit-testable | **yes** |
| B | SQLite (rusqlite bundled) inside the injected DLL | Live queries, but locks, a C build and corruption risk in a DLL ejected constantly | no |
| C | Separate companion process with DB and brain, IPC via files | Most robust, most moving parts | no (A can grow into C) |

Coordinator mechanism, considered:
- **Refactor every feature into a proposal API:** cleanest, but a big rewrite of tested code.
- **Grant tokens (picked):** features keep their passes and rows. While the GM is on they may send only the one purchase the GM granted, and the GM reads their rows (best candidate, cost, score, affordability) to choose. Old claims and holds are ignored while the GM is on. GM off means today's behaviour, unchanged.

## Design
**1. Recorder (`gmrecord.rs`, read-only).** Every 10 s in a live battle, append one JSONL line to `runtime/gm/<matchkey>.jsonl`. The line holds:
- tick, our and enemy factions, difficulty;
- bank and net income;
- the per-slot stats above (cumulative game counters, so a re-inject mid-match loses nothing);
- enemy composition (HP per class);
- our composition;
- the GM's posture and its decision.

The outcome line is written once `_finishedResult` is set, polled before `Battle.Instance` changes.

The match key is `start minute (now − tick/19 s) + factions`. A re-inject within ±2 min with the same factions continues the same file.

**2. Coordinator (`gamemaster.rs`).**
- **Order:**
  - Tier 0: listening posts (hard).
  - Tier 1: units, wargear on existing units and research ranked together in one currency: Δ(enemy-mix-weighted HUD rating) × toughness factor ÷ effective cost (req + P × power + 5 min × upkeep). Wargear has no upkeep, so it beats the Nth bare squad.
  - Tier 2: power generators (hard last).
- **Backlog guard:** no new squad while buyable wargear on existing squads costs more than one squad's price.
- **Posture:** ECO / ARMY / QUALITY / EMERGENCY, from the army-rating ratio, income brake, free population and HQ damage. It only weights categories.
- **Holds:** one grant per pass. The best tier-0 or tier-1 item that is short of money reserves its price against lower items (the same idea as today's holds, but in one place).

**3. Learning (`dow4-inject gm fit` → `runtime/gm/model.json`; the DLL reads it at battle start).**
- **L1, unit trade value** per (enemy faction, our unit):
  - from produced, lost and lifetime per squad, and the army-rating trend while it was fielded;
  - Bayesian shrinkage to 1.0 (k ≈ 6 squads), clamped 0.6–1.6;
  - plus an **exploration bonus** c·√(1/(n+1)) that shrinks as data grows (UCB). Under-tried units get tried and the choice converges.
- **L2, enemy composition prior** per (faction, difficulty, minute): an exponential average of HP share per class. It is blended in as a 2–3 minute look-ahead (counter before their vehicles arrive), and replaces "balanced 1/3" early on.
- **L3, timing:** match length and first contact, feeding economy payback.
- **L4, strategy parameters** per (faction, difficulty):
  - Thompson sampling over a small set of profiles (economy weight, wargear-vs-units weight, aggression of spending);
  - reward is the match result (win 1 / loss 0), with a dense proxy: the army-rating ratio at 10 min;
  - one profile per match, recorded in the JSONL.
- **Safety:**
  - learned values only multiply scores;
  - display-only until `gm learn on`;
  - `gm forget`;
  - the model is tagged with the game version;
  - quits, ejects and unknown outcomes are not losses.

**4. UI and commands.**
- **GAMEMASTER page:**
  - GM on/off, learning on/off;
  - posture and why;
  - ledger (bank, income, holds, unbudgeted spend such as reinforce);
  - the next decision and the top 5 alternatives;
  - the learned table (n, raw, shrunk, bonus, applied);
  - enemy prior versus live;
  - match history.
- **Commands:**
  - read-only: `stats`, `gm report`, `gm history`, `gm model`;
  - state-changing: `gm status` (real pass), `gm on|off`, `gm learn on|off`, `gm forget`, `gm fit`.

## Phases (each tested before the next)
0. `stats` command: walker for ValueTuple-keyed dictionaries, with known answers (Produced == production log; DamageDealt grows).
1. Recorder plus `gm history`, default on (read-only). Verify a file grows and survives a re-inject; the outcome is written at match end.
2. Shadow coordinator: `gm report` and the page show the decision; no sends. Acceptance: with bare Meganobz squads and idle producers, the decision is their wargear.
3. Armed coordinator (`GM_ARMED`, grant tokens): staged test, then the user's switch.
4. `gm fit` with L1 and L2 computed and shown.
5. Learning applied (`gm learn on`).
6. L3 and L4 (strategy bandit).

## Left to the builder
Exact JSONL field names, the posture thresholds (start conservative, log them), and the profile set for L4 (≤ 4 profiles).
