# Dawn of War IV competitive playbook (external research, reference only)

Added 2026-12-05 from research the user supplied. It summarises launch-week streamer consensus, community data sites (dawnofwar4db.com, wikily.gg, metabot.gg, dow4tactics.wiki) and Hotfix 1.0.5 notes. Treat it as **unverified outside knowledge**: per `CLAUDE.md`, the game's own code and data win whenever they disagree, and anything we confirm or refute from the game should be noted in `GAME_NOTES.md` (with a pointer back here).

**Already checked against the game (2026-12-05):**
- Armour formula "Damage Kept = max(10%, 100% − 8% × max(0, Armour − AP))": **confirmed**. `ArmorCalculation.CalculateDamageMultiplierFromArmor` (RVA 0x30D9790) computes `1 − clamp(max(0, Armour − max(0, AP)) × DamageReductionPerArmor, 0, 1)`; live `GameConfiguration.DamageReductionPerArmor = 0.08`, `MinimumIncomingDamageRatio = 0.1`.
- The 10% floor: `MinimumIncomingDamageRatio = 0.1` exists and `DamageModel.ApplyMinimumIncomingDamageRule` applies it; when it applies was not traced.
- Invulnerable saves "negate a flat share": **only half right**. `DamageModel.ConsiderInvulnerabilitySave` uses s = save × (1 − weapon invuln penetration). With `DamageFlags.InvulnerabilitySaveAsDamageEvasionChance` a hit is blocked outright with probability s; with `…AsDamageReduction` the multiplier is min(armour multiplier, 1 − s) (`ApplyArmorAndInvulnerabilitySave`, RVA 0x3281B00). Weapons also carry an invulnerable-save penetration, so "high AP does not bypass a save" holds but some weapons do bypass part of it.
- Moving fire 70%, shooting into melee 70%, melee specialists take 70% melee damage: **confirmed** (`InfantryMovingDamageModifier`, `ShootIntoMeleeFightMultiplier`, `MeleeSpecialistMeleeDamageTakenMultiplier` = 0.7).
- Wargear counters ("Kombi-Skorcha vs infantry/cover, Kombi-Rokkits vs elites/vehicles"): **consistent with the game's HUD ratings** (Skorcha 124 vs light infantry, Rokkit 102 vs vehicles).
- Armour classes: the game's `DamageModel.DamageModelTag` is 0 None, 1 LightInfantry, 2 Infantry, 3 HeavyInfantry, 4 LightVehicle, 5 Vehicle, 6 HeavyVehicle, 7 Monster, 8 Hero, 9 Structure (finer than the playbook's four classes). Weapons carry a per-tag efficiency list (`WeaponSharedSimulationData._damageEfficiency`).
- Unit upkeep (game data `UnitSimulationData._requisitionUpkeep`, per minute): Gretchin 2, Boyz 28, Beast Snaggas 28, Stormboyz 30, Squighogs 30, Flash Gitz 36, Meganobz 46, Deff Dread 52, Gunwagon 60, Gorkanaut 120. Ork unit build costs also list Waaagh (Flash Gitz 10, Meganobz 18, Deff Dread 28, Gunwagon 40, Gorkanaut 70). Paid prices for Hut units (Beast Snaggas, Squighogs) and Flash Gitz/Mekboy were −25% in one match, **consistent** with the playbook's "Beast Snagga Teef (−25% Hut unit cost)" but not traced to it. See GAME_NOTES "Unit production".
- "All production-building research costs 0": Ork researches list a Waaagh amount (28 or 40) in `ResearchSimulationData.Cost`, but during a watch Waaagh kept rising when two such researches started, which fits the playbook's "Waaagh is never spent, it is a threshold". Not yet confirmed with a before/after read at the moment of a start.

---

Dawn of War IV Competitive Playbook: Faction Strengths, Wargear Counters, and All-Matchup Mastery
To climb to the top of the Warhammer 40,000: Dawn of War IV ranked ladder—regardless of which of the four launch factions you main—you must play around the early competitive hierarchy established across high-MMR YouTube and Twitch streams following the game's December 3, 2026 global release and December 4 Hotfix 1.0.5. In the current meta, Adeptus Mechanicus and Necrons hold the top two ladder spots through compounding mid-to-late-game cost discounts and sustained attrition, while Space Marines and Orks rely on sharper early-to-mid timing windows before opposing economies outscale them. Across competitive broadcasts from Turin, BikeRush, Faraam, Enticity, BlueInferno, Hupsaiya, VulcanHDGaming, uThermal, VortiX, and LucifroN7, launch-week PvP revolves around high-mobility melee disruption—using fast units such as Outriders, Squighog Boyz, Canoptek Scarabs, and Sicarian Ruststalkers to lock enemy gunlines in sticky melee while winning the map's resource and free-research race. (Only four factions—Space Marines, Orks, Necrons, and Adeptus Mechanicus—are playable in multiplayer at launch; Astra Militarum appear in the campaign prologue and Last Stand waves, with a fifth playable faction slated for post-launch expansion.)

Three critical caveats govern every tier placement and matchup lean in this guide as of December 5, 2026. First, no large-sample public faction win-rate dataset exists yet: the in-game ranked leaderboard merges 1v1, 2v2, 3v3, and Free-For-All results into a single Elo-style Overall MMR pool, and independent editorial trackers have verified only seven Advance Access ranked replays. Consequently, faction tiers reflect high-MMR streamer consensus and data-mined game files rather than official tournament win rates. Second, Hotfix 1.0.5 substantially reshaped launch-week balance by nerfing the Technoarcheologist's Litany of the Electromancer (especially against vehicles and structures), fixing invulnerability-stacking exploits on the Skitarii Marshal (Directed Binharic Entanglement, Cantic Thrallnet, Battlefield Processing Cortex) and Necron Chronomancer (Timesplitter Mantle, Autodivinator), patching attached-commander melee-weapon and weapon-swap HP bugs, and cutting Space Marine Orbital Reserve costs for Redemptor Dreadnoughts, Terminators, and Eradicators. Third, raw base-stat, equal-price duel simulations from dawnofwar4db.com rank Space Marines first (65% average duel win rate) and Necrons last (22%), inverting real ladder strength because paper duels omit Necron Power Crucible discounts, free Resurrection Galleries, AdMech Noosphere scaling, and Space Marine squad replacement costs.

Ranked Consensus Tier (Patch 1.0.5)    Faction    Peak Power Window    Strongest Formats & Modes    Core Competitive Win Condition    Primary Structural Weakness
S (Ladder #1)    Adeptus Mechanicus    Mid-to-Late (3:30 onward)    1v1, 3v3, Annihilation
Noosphere unit discounts (up to -70%), Ruststalker/Vanguard tempo, Emanatus bunkers, 7s Shroudpsalm cycling, Lv 5 Kastelans & Lv 7 Skorpius

Severing single bridging Cogitator Relays collapses tech levels; flamers bypass 85–100% of Emanatus cover

S / A+ (Ladder #2)    Necrons    Late Game (8:00 onward)    1v1, 2v2/3v3, Annihilation
Power Matrix +20% combat aura, Power Crucible cost-halving (-50% cap), 0-Dominion Resurrection Galleries, Range-90 Deathmarks, Translocation base-snipes

Zero directional cover; Speed 2.3 Warriors get kited; fragile 1,800-HP outer Convergences

B+ (High-Skill Tempo)    Space Marines    Early Game (0:00–6:00)    Maelstrom, 2v2, 1v1 Rush
Chaplain + Speed 16 Outrider raids, Armour of Contempt + Veterancy damage scaling, Hammerfall Bunker drops, Thunderhawk Relay free full-heals

Steepest Requisition/Power costs and squad upkeep; 0% recruitment discounts; vehicles lack Armour of Contempt

B / A- (Timing Specialist)    Orks    Mid Game (Waaagh! Surge)    1v1, Domination, Open Maps
Beast Snagga (3,000 HP) & Squighog cavalry map flood, armed forward construction, free-cooldown Stratagems, 70-Waaagh! banner push

T1 Sluggas/Shootas are economic traps until 70 Waaagh!; prolonged fights bleed upkeep; struggles into fortified AdMech bunkers

Core Combat Math, Economy Rules, and Competitive Habits
Winning consistently across all four rosters starts with understanding the underlying combat and economic formulas documented in launch-build data trackers (wikily.gg, dawnofwar4db.com, metabot.gg, and dow4tactics.wiki). Almost every suboptimal wargear purchase on the early ladder stems from misreading how Armour Value, Armour Penetration (AP), Armour Class, and cover mechanics interact.

Armour Penetration, Invulnerable Saves, and Cover Bypass
Every unit carries two separate defensive properties: a numeric Armour Value (0–10) and an Armour Class (Light Infantry, Heavy Infantry, Vehicle, or Structure). Lore assumptions frequently mislead players on Armour Class: Infiltrators, Intercessors, Assault Intercessors, Bladeguard Veterans, and even Armour 6 Necron Lychguard are classed as Light Infantry, whereas Outriders, Terminators, Eradicators, and Squighog Boyz take Heavy Infantry damage, and AdMech Kastelan Robots carry Vehicle armour class (making anti-vehicle weapons like Twin Cognis Lascannons deal ×1.5 damage to them). When a weapon hits, its base damage uses the efficiency multiplier for that Armour Class, and its AP is compared against the target's Armour Value: if AP equals or exceeds Armour, 100% of the damage lands; every point of Armour above AP reduces damage by 8%, down to a 10% floor (Damage Kept = max(10%, 100% − 8% × max(0, Armour − AP))).

After armour mitigation, Invulnerable Saves negate a flat share of incoming damage regardless of AP—most prominently Bladeguard Veterans (50%), Canoptek Wraiths (40%), Chronomancer (40% base), Skitarii Marshal (20%), and Terminators, Skitarii, Electro-Priests, Skorpekh Lord, and Company Master (15%). High AP does not bypass an Invulnerable Save; volume of fire, area-of-effect (AoE) damage, or save-ignoring abilities do. Four flat combat modifiers layer on top of armour and saves: shooting while moving reduces ranged DPS to 70%, shooting into an active melee reduces ranged DPS to 70%, melee specialists take only 70% of incoming melee damage, and retreating squads receive 30% less damage. Directional cover blocks 50% of frontal ranged fire, while garrisons and AdMech Emanatus Field Generators block 100% of frontal ranged fire to their occupants—yet flamers bypass 85% to 100% of cover and garrison protection, and Necrons receive zero benefit from directional cover or garrisons.

In live matches, this formula creates a sharp two-stage wargear pivot. During the opening minutes against Armour 1–3 troops (Slugga/Shoota Boyz, Scarabs, Skitarii, Infiltrators), cheap AP 1–3 high-rate-of-fire weapons deliver full output. The moment opponents cross Armour 6+—starting as early as 1:31 for Space Marine Intercessors after Enhanced Physiology, or when Lychguard (Armour 6), Kastelans (Armour 7), Bladeguard (Armour 7), Terminators (Armour 8), and vehicles (Armour 7–10) deploy—AP 1 small arms forfeit 40% to 72% of their damage before invulnerable saves apply. Pivoting into AP 6–8+ weapons—such as Ork Monster Hunterz (+4 AP) and Thump Guns, Space Marine Heavy Melta Rifles and Assault Cannons, Necron Gauss Blasters and Hyperphase Reap-Blades, or AdMech Plasma Calivers, Corpuscarii, and Ferrumite Cannons—prevents stalemates that feed enemy veterancy.

Economy Tax Brackets, Upkeep, Free Research, and Competitive Controls
In standard multiplayer, Space Marines, Orks, and Adeptus Mechanicus run on Requisition and Power (starting at 400 Requisition and 0–30 Power depending on map and lobby preset, with untaxed HQ base income of ~310 Requisition/min and 15 Power/min), whereas Necrons spend solely Dominion (starting at 20–30 Dominion, with ~24.6/min recorded from the initial Tomb Citadel footprint in guides-factory.com testing). Four competitive macro and control habits directly decide high-MMR matches:

Respect Progressive Tax Brackets and Spend Continuously: Captured Requisition income above 300/min is taxed at 10%, above 500/min at 33%, and above 800/min at 66%; captured Power income is taxed at 10% above 90/min, 30% above 105/min, and 50% above 120/min. High-level guides recommend fully upgrading two safe Requisition points and one Power Node before over-expanding, while converting excess income immediately into units and wargear rather than banking.

Manage Per-Squad Upkeep and Restrict Auto-Reinforce: Supply Cost upkeep is charged per squad, not per model—a single surviving marine or Ork costs the same Requisition per minute as a full squad. Furthermore, leaving Auto-Reinforce enabled across your whole army during a losing engagement drains your bank buying models that die immediately; toggle Auto-Reinforce only on frontline squads holding fights you expect to win.

Never Leave Free Research Idle: All 71 active production-building researches in the launch build cost 0 Requisition, 0 Power, and 0 Dominion—requiring only 60 to 180 seconds of time without pausing unit production. As WintergamingTV and Dawn Of War Central stress, clicking every newly completed structure immediately to queue research unlocks free armour, damage, and economy spikes.

Override Casual Controls and Compensate for Launch Netcode: Rebind Q to Attack-Move (default Y), E to Halt (default C), and F1–F5 to HQ, Production 1–3, and Research so you macro without leaving combat. Manually bind Stratagem Slot 5 before playing Adeptus Mechanicus, as both default keyboard profiles leave Slot 5 unbound. Avoid relying on the right-click-drag "Attack Box" in competitive duels: while useful in emergencies, it distributes damage across multiple targets instead of focus-firing down models one squad at a time. Use cancel-retreat whenever disengaging from sticky melee or AoE Stratagems—wait until the overhead retreat icon turns from red (locked) to yellow (cancellable), then abort the fallback to keep squads near the front. Because launch multiplayer routes unit selection through server/peer confirmation with ~150ms+ baseline delay and occasional dropped commands in high-ping lobbies, always visually verify that your R retreat order registered before shifting the camera.

Asymmetric Faction Engines, Scaling Curves, and Format Shifts
Dawn of War IV pits four fundamentally incompatible spatial engines against each other, meaning a build order alone is never enough—you must execute your own territorial loop while breaking your opponent's infrastructure. Space Marines play an orbital tempo loop, constructing structures anywhere in vision, deploying Orbital Reserve Drop Pods, and cycling bruised infantry through a Thunderhawk Relay for free full heals—leaving them acutely vulnerable to Power Node denial and Relay snipes. Orks run an aggressive forward base-crawl, dropping cheap armed Boyz Forts and Waaagh! Banners across contested lanes to fuel combat-driven Waaagh! surges—meaning opponents break them by starving early skirmishes and denying prolonged brawls. Necrons expand outward from their Tomb Citadel by placing Convergences of Dominion strictly on the rim of their Power Matrix, rallying safe Resurrection Galleries into the Citadel so revived squads deploy out of forward Tomb Pylons—making outer Convergences and Power Crucibles the mandatory raid targets. Adeptus Mechanicus expand a linked Noosphere Network mesh anchored by directional Emanatus Field Generators that block 100% of frontal ranged fire—leaving them vulnerable to severing single-link bridging Cogitator Relays, rear-arc flanking, and flamer bypasses.

Beyond spatial layout, the economic gap between compounding recruitment discounts and flat per-squad upkeep explains why Adeptus Mechanicus and Necrons outscale Space Marines and Orks in prolonged matches.

Game mode and player count further shift faction strength. In 1v1 Annihilation (the Quick Match default, where destroying every completed enemy HQ wins immediately—frequently ending in base races where an unfinished backup HQ will not save you), Adeptus Mechanicus and Necrons hold the edge. In Domination, Orks rise sharply because inexpensive squads and armed forward buildings contest Strategic Positions simultaneously. In Maelstrom, where dynamic objectives begin spawning at 1:07 and accelerate from every 90 seconds down to every 20 seconds after minute 16, Space Marines gain substantial value from Drop Pods, Infiltrators, and Thunderhawk Redeployment. In 2v2 and 3v3 team games, forced resource sharing splits half of captured point income across teammates. Because Necrons derive most Dominion from Matrix surface area rather than Requisition posts, they become dominant on low-income 3v3 maps such as Labyrinth of Steel and can scale to carry late-game team fights when screened by an ally—whereas pairing Space Marines (early pressure) with Necrons or Adeptus Mechanicus (late scaling) forms the strongest coordinated 2v2 duo.

Space Marines: Early Tempo, Veterancy, and Orbital Mobility
Faction Identity and Competitive Win Condition
Space Marines combine Blood Ravens and Dark Angels commanders into a single multiplayer tech tree. Although beginner guides frequently recommend them for straightforward controls, ranked PvP specialists—including BlueInferno, Faraam, and top Ork ladder players—characterize Space Marines as the hardest, most micro-demanding army to win with at high MMR. Every infantry squad carries steep upfront costs (350–550 Requisition), heavy per-squad upkeep (24–44 R/min), and 0% recruitment discounts, meaning a single squad wipe permanently cripples your economy.

Space Marines win by inflicting decisive early economic wounds (Minutes 0:00–6:00) through four interlocking advantages. First, they are the only faction whose Veterancy increases damage (+5% per level, up to +50% damage and +100% HP at Rank 10) alongside +400 Armour of Contempt overshields gained on level-ups, kills, and model losses—turning the 2 CP Battle Honours Stratagem (+11,000 XP) into an emergency mid-fight shield and combat steroid. Second, the Thunderhawk Relay (150 R / 15 P) loads up to 3 eligible squads (waiting 14–16 seconds for the first squad, plus 4 seconds per additional squad) and redeploys them anywhere in vision at 100% HP and full model count for 0 Requisition, saving 113–125 R per replaced model on Bladeguard, Eradicators, and Terminators, and even healing single Warsuits or Redemptor Dreadnoughts. Crucially, Outriders, Gladiators, and Repulsors cannot enter the Relay or Orbital Reserves, and destroying a loaded Relay kills every unit inside. Third, Space Marines build anywhere in vision without builders (faster inside Chapter Keep aura), and Auspex Shrine I (50 R / 15 P) pays back its Requisition in just 46 seconds—the fastest payback in the game—though Power is your #1 bottleneck, requiring your starting Infiltrator to capture a Power Node first. Fourth, Hotfix 1.0.5 reduced Orbital Reserve costs for Eradicators (520 R / 30 P), Terminators (630 R / 50 P), and Redemptor Dreadnoughts, reviving Drop Pod snipes onto enemy Power Nodes, Galleries, and Relays while leaving behind a 1,000-HP Storm Bolter Drop Pod (11.67 DPS, Vision 55).

Space Marines Commanders and Matchup-Specific Wargear
Commander (Tier & Cost)    Stats & Attach Bonus    Best Matchup & Squad Pairing    Core Competitive Wargear Loadout    Unique Stratagem & Timing Window
Chaplain Ezrael (S Tier · 550 R / 40 P)

1,600 HP · Arm 5 · Speed 16 · Litany of Hate (+30% melee dmg) & Spiritual Leader (+20% AoE dmg + AoC)

All matchups (Best 1v1 pick). Attach to 2+ Outrider Squads (V); re-attach after every K charge

Mantra of Strength (100 R) + Litany of Faith (50 R / 20 P, DR + AoC refill) + Hammer of Wrath (90 R / 15 P, knockdown charge) or Aura of Dread (100 R / 10 P, enemy dmg debuff)

Angels of Death (4 CP, 180s CD): Global -30% enemy damage for 20s; pop on Ork Waaagh! or Necron Solar Pulse

Captain Cyrus (A Tier · 350 R / 30 P)

800 HP · Arm 3 · Range 90 · Stealth · Tactical Precision (+40% ranged dmg)

vs. Orks / AdMech / SM Mirror. Pair with Eliminators or Intercessors; dies instantly if left unattended

vs. Infantry/General: Instigator Bolt Carbine (100 R / 10 P, 157 DPS AP 5) + Strategic Expertise (150 R, global dmg/CP) + Multi-Spectrum Array (50 R / 20 P, detection vs. Ruststalkers/SM) or Master of Deceit (50 R / 20 P, squad stealth). vs. Vehicles/Solo: Combi-Plasma (200 R / 30 P, AP 7/8) + Haywire Mine (150 R / 30 P)

Thunderhawk Cluster Bombs (7 CP, 35s CD): AP 8 blast; punishes stationary Flash Gitz, Deathmarks, Kastelans, and repair crews

Company Master Astoran (A Tier · 450 R / 50 P)

3,000 HP · Arm 7 · 15% Invuln · Rites of Battle (+20% dmg, -10% taken) & Battle Cry (+75% melee AoE)

vs. Orks / Necron Melee / Late Push. Frontline anchor for Bladeguard Veterans or Terminators

Bladeguard Wall (vs. Orks/Melee): Thunder Hammer / Storm Shield (130 R / 20 P, AP 7) + Iron Resolve (90 R / 10 P, +15% invuln save for unit) or Calibanite Knight (120 R / 10 P). Terminator Gunline (vs. Necrons): Assault Cannon / Power Fist (300 R / 30 P, 240 DPS AP 8) + Fear Made Manifest. Backline Snipe: Thunder Hammer + Teleport Beacon (150 R / 25 P)

Veteran Reinforcements (8 CP, 240s CD): Drops a free Terminator Squad (550 R / 40 P value) anywhere in vision

Chief Librarian Jonah Orion (C Tier · 350 R / 50 P)

2,000 HP · Arm 4 · Mental Fortress (psychic/status immunity)

Situational vs. AdMech / Ork blobs. Attach to ranged squads (loses AoE spell casts in melee)

Blob Nuke (vs. AdMech/Orks): Emperor's Wrath (200 R / 10 P, mandatory) + Fury of the Ancients (130 R / 20 P) + Psychic Mastery (100 R / 30 P). Gunline Shield (vs. Necrons): Telekine Dome (100 R / 20 P) + Might of Heroes (90 R / 10 P)

Precognition (4 CP, 240s CD): Global Fog-of-War reveal for 25s to spot stealth/Necron Pylons and drop Reserves

Space Marines Unit and Structure Wargear Guide
Unit / Structure (Cost · Tier)    Priority Wargear / Swap (Cost)    Buy Against Whom & Why    Skip / Trap Warning
Outrider Squad (450 R / 15 P · S)

No unit wargear; queue Armoury research Devastating Charge (+20% melee)

All matchups: Speed 16 cavalry shreds ranged infantry, hunts Necron Convergences & AdMech Relays

Cannot use Reserves or Thunderhawk Relay; reinforce manually and avoid charging into Emanatus/lascannon traps

Infiltrator Squad (350 R · S)

Helix Gauntlet (140 R / 15 P, Vet 2)

All matchups: Passive free model regeneration preserves veteran scouts (cast 2 CP Battle Honours to hit Vet 2 early)

Skip Comms Array (60 R / 10 P) unless racing Veteran Reinforcements / Cluster Bombs; never open 4× Infiltrators vs. Orks

Eradicator Squad (450 R / 20 P; Res. 520 R / 30 P · S)

Heavy Melta Rifles (150 R / 25 P, AP 8)

Always: Huge damage spike vs. Armour 6–10 vehicles, Kastelans, AdMech Sensoriums, Power Nodes, and Monoliths

Cannot fire while moving—Drop Pod directly into range 38 onto priority structures/tanks and extract via Relay

Assault Intercessors (400 R · A)

Jump Packs (30 R / 10 P) → Power Sword / Hand Flamer (20 R / 5 P) OR Thunder Hammer / Plasma Pistol (30 R / 5 P)

Jump Packs ALWAYS (+300 HP to 2,000 HP + leap). Take Hand Flamer vs. Orks, AdMech Emanatus bunkers/Ruststalkers, Necron Warriors; Thunder Hammer vs. SM mirror, Kataphrons, heavy armour

Never leap isolated squads into unsupported Ork mobs—you hand them free Waaagh!

Bladeguard Veterans (500 R / 20 P · A)

No unit swaps; pair with Burning Hatred research (+50% AoC) & Astoran's Iron Resolve

vs. Orks (Beast Snaggas), Necron Skorpekhs/Warriors, AdMech Ruststalkers: 50% Invuln + 2,400 HP dominates melee

Slow foot speed—deliver via Orbital Reserves or Thunderhawk Relay straight into combat

Terminator Squad (550 R / 40 P; Res. 630 R / 50 P · A)

Assault Cannon (60 R / 10 P, AP 8, Range 50) OR Heavy Flamer (70 R, AP 4)

Assault Cannon vs. Necrons, SM mirror, heavy armour, and all-purpose fire (boosts DPS vs. every class). Heavy Flamer ONLY vs. dug-in AdMech bunkers or Ork chaff

Too slow to chase early AdMech skirmishers; deploy via Reserve/Relay or Astoran's 8 CP Stratagem

Eliminator Squad (450 R · A)

Default Bolt Sniper (Range 90) → Las Fusils (100 R / 15 P)

Keep Bolt Snipers vs. Necrons (outranges Sentry Pylons, matches Deathmarks), Orks, and commanders; buy Las Fusils once vehicles/walkers appear

Skip Instigator Bolt Carbine (30 R); cannot fire on the move—screen against Scarabs and Ruststalkers

Intercessor Squad (400 R · B)

Auxiliary Grenade Launcher (30 R / 5 P, AP 8 AoE) + Auto (80 R) or Stalker Bolt Rifles (90 R) + Sergeant weapon

Grenade Launcher nearly always (melts Warriors/structures). Auto Bolters + Hand Flamer (30 R / 5 P) vs. Orks & AdMech Ruststalkers; Stalker Bolters + Thunder Hammer (30 R / 8 P) vs. SM & Necrons

Default Bolt Rifle is free and balanced—only swap rifles when countering a clear enemy armour skew

Invictor Warsuit (470 R / 40 P · C)

Twin Ironhail Autocannon (40 R / 15 P)

All general matchups: Immediate mandatory swap—default Incendium flamer suffers from range 20

Keep default Incendium Cannon ONLY when explicitly rushing AdMech Emanatus bunkers (90% garrison bypass)

Redemptor Dreadnought (550 R / 55 P · C/B)

Anti-Armour Pattern (80 R / 20 P, AP 13 Plasma) OR Anti-Infantry Pattern (70 R)

Anti-Armour vs. Necrons, SM mirrors, vehicles, and elites (set to ranged stance!). Anti-Infantry (Fragstorm + cover-negate) vs. Ork mobs/AdMech cover

Vehicles lack Armour of Contempt; never walk blindly into Eradicators, Flash Gitz, or Lascannons

Gladiator Reaper / Valiant (600 R / 65 P · B/C)

Keep Reaper Pattern (AP 6 Gatling) OR swap to Valiant Pattern (+100 R / +20 P, AP 9–10)

Keep Reaper vs. Scarabs, Skitarii, Boyz, and light walkers (Outriders/Deffkoptas/Ironstriders). Upgrade Valiant (Range 70, 229 DPS) vs. heavy tanks, Kastelans, Monoliths, Gunwagons

Cannot use Reserves/Relay; use Power of the Machine Spirit safely behind your frontline

Repulsor Executioner (700 R / 85 P · B)

Default Macro Plasma vs. Heavy Laser Destroyer (200 R / 40 P)

Keep Macro Plasma vs. Orks & infantry-heavy armies (204–289 Heavy DPS). Take Heavy Laser Destroyer vs. SM mirrors, AdMech tanks, Necron heavies, and structures (231–265 Vehicle DPS)

Steep 80 R/min upkeep and no Armour of Contempt—use as a sudden siege wall, never exposed to Immortals/Eradicators

Hammerfall Bunker (450 R / 80 P · S)

Heavy Flamer Arrays (100 R, 15s)

Drop aggressively on contested Power Nodes vs. Necrons/SM/AdMech; buy Heavy Flamer Arrays vs. melee dives (Scarabs, Ruststalkers, Boyz)

Never drop an isolated bunker where Orks can mob it with cheap Boyz to farm free Waaagh!

Space Marines Free Research and Core Openers
Queue free structure research continuously: at the Chapel Barracks, prioritize Enhanced Physiology (60s: +1 Armour on Infiltrators to 4, +2 Armour on Intercessors to 6—cutting AP 1 small-arms damage by 40%) and Take and Hold (60s: +100% capture speed; take first if opening an immediate Barracks), then Vanguard Tactics (120s: tighter stealth reveal and reduced ranged damage). At the Armoury, run Devastating Charge (180s: +20% Outrider melee damage) → Reinforced Bulwarks (+1,000 HP on Auspex Shrines, +10% vehicle HP) → Armoured Spearhead (+15% invuln on tanks/Dreadnoughts). At the Sanctum, queue Burning Hatred (150s: +50% Armour of Contempt per kill) → Terrifying Efficiency (+15% Sanctum damage); at the Strategium, take Lightning Deployment (120s: -25% Reserve/Relay prep time) and Battle Drill Recall (150s: Vet 1 start).

Opener 1: Chaplain Rush into Speed 16 Outriders (Universal 1v1 Meta)
Popularized by BikeRush and Turin, this build starts by capturing your nearest Power Node immediately, building Power Generators by 0:35–0:55, dropping Auspex Shrine I (50 R / 15 P) on safe Requisition points, and either training a second Infiltrator at 0:00 (for dual-lane scouting) or rushing straight into Chaplain Ezrael (550 R / 40 P). Drop an Armoury inside Chapter Keep aura (~1:54 on simulated planner timings from dow4tactics.wiki), queue Outriders alongside Devastating Charge (~2:53, fielding at 3:13), attach 2–3 bike squads to Ezrael (V), and raid enemy Power Nodes, Convergences, and Relays non-stop—remembering to re-attach bikes after every K Hammer of Wrath charge.

Opener 2: Chapel Barracks Tempo into Invictor / Bladeguard
Against aggressive Ork Beast Snagga or AdMech Ruststalker openings, drop a Chapel Barracks early (~0:20), queue Enhanced Physiology to hit Armour 6 Intercessors with Auxiliary Grenade Launchers and Hand Flamers, add Jump Pack Assault Intercessors, and build a Thunderhawk Relay beside your forward Barracks. From there, pivot into either a Vanguard Invictor Warsuit (Autocannon vs. open lines; Incendium Flamer vs. AdMech Emanatus bunkers) or a Sanctum for Bladeguard Veterans and Reserve Heavy Melta Eradicators.

Orks: Forward Base-Crawl, Waaagh! Tempo, and Beast Snagga Dominance
Faction Identity and Competitive Win Condition
Orks excel at mid-game timing pushes, map saturation, and forward armed base-crawling: every Ork infantry squad can drop and assemble armed buildings directly on the frontline (assisted by Gretchin when an Ork stands nearby), and all progression revolves around the Waaagh! meter. Crucially, Waaagh! is never spent: crossing cumulative thresholds at 5, 10, 18, 28, 40, 55, and 70 Waaagh! permanently unlocks tech buildings, commanders, units, and all 6 Ork Stratagems, which cost 0 Command Points and fire strictly on cooldown.

Two verified engine mechanics define competitive Ork play. First, early combat builds Waaagh! roughly ten times faster than passive banners: dealing your first 1,700 points of combat damage awards +6.0 front-loaded Waaagh! (+1 W at 200, 500, 800, 1,100, 1,400, and 1,700 damage, then +0.3 W per 600 damage), whereas a 70 R Waaagh! Banner generates only +0.656 W/min (~15 minutes for 10 W alone). Fight early to reach 10 W and 18 W minutes ahead of passive opponents, while planting Waaagh! Banners on objectives both to stop Scarab decaps and because Unleash Da Waaagh! (70 W: +50% damage and double attack speed globally for 40s) stacks an extra +50% damage within radius 30 of surviving Banners. Second, skip early Slugga and Shoota Boyz: top Ork specialists (including BlueInferno and ranked ladder players) warn that 160 R basic Boyz have only 1,200–1,400 HP, Armour 1, low DPS, and 28 R/min upkeep, whereas Beast Snagga Boyz cost 150 R / 15 P for the exact same 28 R/min upkeep while bringing 3,000 HP (Armour 3, rising to 4 with 'Arder Armour) and winning 91% of raw base-stat duels. Even when basic Boyz drop to 0 R / 1s build time at 70 Waaagh! (capped at 20 squads), each free squad still deducts 28 R/min upkeep—place 2–3 forward Boyz Forts before peaking at 70 W, flood free Boyz straight into combat as meatshields behind your veteran core, and never let 20 idle Boyz bankrupt your economy.

Ork Commanders, Psykers, and Matchup-Specific Wargear
Commander / Psyker (Tier & Cost)    Stats & Attach Bonus    Best Matchup & Squad Pairing    Core Competitive Wargear Loadout    Unique Stratagem & Pro Trick
Beastboss on Squigosaur (S Tier · 550 R / 40 P · 18 W)

2,800 HP · Arm 5 · Da Old Ways (+dmg vs. vehicles/monsters) & Beastly Rage (+AoE dmg/Waaagh!)

All matchups (Best 1v1 Ork pick). Lead 4–6 Squighog Boyz packs raiding power & backlines

Squighog Raider (General/SM/Necrons): Beast Hammer / Kustom Shoota (220 R / 40 P, AP 6 melee) + Bosspole (130 R / 20 P, dmg/XP/regen) + 'Ere We Go! (150 R, knockdown charge). vs. Heavy Vehicles: Beast Hammer / Bigga Thump Gun (180 R / 30 P) + Bigkilla Boss (150 R). vs. Bladeguard/Skorpekhs: Single-Minded Predator (100 R / 30 P, auto-cast devour) + Ferocious Roar (150 R / 20 P)

Feral Intervention (18 W, 240s CD, free Squighog Boyz). Pro Trick: Cast 10 W Beastly Intervention right before mounting at 18 W to bank an extra free Beast Snagga squad!

Warboss Gorgutz (B Tier · 400 R / 30 P · 18 W)

3,500 HP (Highest) · Arm 6 · I'm Outta 'Ere (escape teleport) · Youz Fight For Me Now! (+20% HP, +15% dmg, +20% XP, +2 AP, +Waaagh!)

vs. AdMech Fortifications / Necron Galleries / SM Bunkers. Attach to ranged Meganobz or Flash Gitz (note: Patch 1.0.3 guides flagged a Boss Pole attach wipe bug; Hotfix 1.0.5 patched commander attach bugs—verify before relying on it)

Structure Bully (Main Build): Kustom Shokk Rifle (200 R / 10 P, deletes turrets/posts) + Ded 'Ard Armour (200 R). Anti-Skitarii Dakka: Twin Big Shoota (200 R / 40 P, Eat Dakka! — cast OUT of melee!) + Flashy Stikkbombz (230 R / 20 P, AP 8 cover-negate). Anti-Vehicle: Kustom Mega-Blasta (150 R / 10 P) + 'Ard as Nails (100 R / 10 P)

Dakka! Dakka! Dakka! (20 W, 240s CD): Radius-12 zone granting +30% all damage & +20% XP for 20s; drop on Flash Gitz/Gunwagons

Beastboss on Foot (B Tier · 375 R / 20 P · 10 W)

2,800 HP · Arm 4 · Only Ork commander affordable on starting 10 W

Early Tempo Brawl / Nob Trainer. Attach to Beast Snaggas or rotate onto Meganobz to power-level them

Field Clearer (vs. AdMech/Mirror): 'Uge Beastchoppa / Big Slugga (200 R / 10 P, AoE swing) + Cybork Strength (150 R / 15 P, AP 8 stun with 1,000% vehicle/monster efficiency) + Beastgob (80 R / 40 P, manual cast). Nob Trainer: Beast Hammer / Thump Gun (130 R / 5 P) + Bosspole (100 R / 15 P)

Beastly Intervention (10 W, 200s CD): Drops a free Beast Snagga Boyz squad onto enemy Auspex Shrines or flanks

Wurrboy (Non-Commander Psyker · S Tier · 200 R / 30 P · 18 W)

1,700 HP · Arm 4 · Bitin' Jawz (30s CD AoE psychic nuke)

vs. Space Marines & Necrons: Build 2–3 Wurrboys—Bitin' Jawz deletes Marine squads & Warrior bricks

No modular wargear slots; protect behind Beast Snaggas and garrison when defending

Skip Buzzsnap (400 R / 20 P, C Tier): double the Requisition for poor duel value (32%)

Ork Unit Wargear Guide
Unit (Cost · Tier)    Priority Wargear / Swap (Cost)    Buy Against Whom & Why    Skip / Trap Warning
Beast Snagga Boyz (150 R / 15 P · S)

Thump Gun (20 R / 5 P, req. 7 W, 2 slots) + Mobbin' Up I & II (70 R each at Vet 3 & 6)

Mandatory in every matchup: Thump Gun nearly doubles vehicle damage (20–60 → 58–113), melts listening posts in ranged stance, and farms rapid XP for Mobbin' Up (up to 20 models / 6,000 base HP)

Research Monster Hunterz (+4 AP at 28 W) vs. Space Marines and Necrons

Squighog Boyz (250 R / 20 P · S)

Stikka Throw (cover-negating AoE) + Mobbin' Up I (90 R / 5 P) & II (180 R / 10 P)

All matchups (especially vs. SM & Necrons): Speed 10 raiders deny Power Nodes; Stikka Throw deals 14× base damage to vehicles and punishes bunched infantry

Cap at ~5 squads (150 R/min upkeep) before upgrading Power and switching into Gunwagons

Gunwagon (500 R / 50 P · 40 W · S)

Killkannon (70 R / 15 P) OR Zzap Gun (90 R / 20 P, req. 55 W)

Killkannon (AoE) vs. AdMech infantry, Necron Warriors, and Ork mirrors; Zzap Gun (480 dmg anti-vehicle) vs. SM tanks, Skorpius, Doomstalkers, Monoliths. Pair with a Mekboy (120→240 HP/s repair)

Research 'Ard Case (40 W, boosts HP 6,500 → 8,450) and Extra Gubbinz (+2 Armour to 9)

Flash Gitz (250 R / 25 P · 10 W · A)

Mobbin' Up I (150 R, Vet 3) & II (250 R, Vet 6)

vs. Vehicles & Heavy Armour (SM/AdMech/Necrons): AP 7 Snazzguns carry ×1.55 vehicle efficiency (143% damage into Armour 8 Redemptors) and shred Bladeguard, Kastelans, and Ironstriders

Useless in melee—always screen behind Beast Snaggas, and queue More Dakka! (+25% dmg)

Deffkoptas (300 R / 20 P · A/B)

Mobbin' Up I (80 R / 5 P)

vs. Necrons & AdMech: Flying raiders bypass terrain to snipe Resurrection Galleries, Cogitator Relays, and bully slow Warriors

Fragile against lascannons and Eliminators; harass flanks rather than trading into gunlines

Meganobz (350 R / 40 P · 18 W · B/A)

Kombi-Skorcha (50 R, 28 W, up to 3) OR Kombi-Rokkit Launcha (60 R / 3 P, 28 W, up to 3) + Mobbin' Up I/II (100/200 R)

Kombi-Skorcha (+AP 8 Killsaw, cover/garrison bypass) vs. AdMech Emanatus bunkers, SM cover, Ork mirrors. Kombi-Rokkits (ranged AoE + knockback) vs. SM elites/vehicles & Necron blobs

Slow speed (4.5); do not spend early Power on Meganobz before securing map control

Stormboyz (210 R / 5 P · B)

Mobbin' Up I & II (50 R each, Vet 3 & 6) + free Ded 'Ard (+2 Armour)

vs. AdMech & Space Marines: Cliff-jump past Emanatus front shields to snipe 1,600-HP Cogitator Relays and lock Skitarii Rangers / Eliminators in melee

Retreat early to preserve veterancy; avoid jumping blindly into waiting Bladeguard or Ruststalker traps
Slugga / Shoota Boyz (160 R → 0 R at 70 W · B)

Boss Nob (10 R / 5 P, Vet 1) + Burna (30 R on Sluggas) or Big Shoota (30 R on Shootas)

Skip early; at 70 Waaagh!, flood 0 R un-upgraded Boyz as expendable chaff; add Burnas only when clearing stubborn cover/garrisons

Never buy upgrades on throwaway free Boyz, and watch their 28 R/min upkeep cap

Deff Dread (430 R / 40 P · 28 W · D)

Twin Skorchas (flamers) OR Kustom Mega-Blastas (90 R / 10 P)

Generally skip (poor pathing and eclipsed by Meganobz/Gunwagons). Use Flamers vs. infantry swarms or Kustom Mega-Blastas (212–256 vehicle dmg) only if short on Gunwagon Waaagh!

Skip Killsaws (90 R) outside pure Slugga mirrors

Gorkanaut (800–1,000 R / 100–120 P · 70 W · A/B)

Built on-field like a structure (800 R / 100 P in unit cards; 1,000 R / 120 P in build-menu placement guides); use Superfuelled Boiler (AP 10 charge) & Try Dat Button!

Game-ending finisher alongside 2 Gunwagons and a Mekboy repair escort

120 R/min upkeep plus 70 W free Boyz pushes income negative if built before your final push

Ork Free Research and Core Openers
Queue free upgrades immediately: at the Beast Snagga Hut, start 'Arder Armour (90s: +1 Armour on Beast Snaggas, Stormboyz, Flash Gitz, Wurrboys—does NOT affect Squighogs, Meganobz, or Deffkoptas) and Squighog Capture Speed (+150%), followed by Beast Snagga Teef (-25% Hut unit cost) and Monster Hunterz (28 W, 120s: +4 AP on Beast Snaggas & Squighogs). At the Boyz Fort, queue More Dakka! (90s: +25% Flash Gitz/Shoota ranged damage) → Ded 'Ard (90s: +2 Armour on Stormboyz/Sluggas) → Extra Teef (-35% build time). At the Mekboy Workshop (5 W), prioritize Bigga Waaagh! and +15% melee damage; at the Scrap 'Eap (10 W), take Extra Gubbinz (+2 Armour on vehicles/Deffkoptas) and 'Ard Case (40 W).

Opener 1: Beast Snagga / Squighog ("Pig") Rush (Ranked Standard)
Featured by BikeRush and BlueInferno, this opener starts with 3 Gretchin (or 1 Slugga Boyz for ultra-fast Power), secures two Power Nodes, drops a Beast Snagga Hut (100 R / 5 P), and trains Beast Snagga Boyz (~0:35) into 3–5 Squighog Boyz (~2:16) while locking points with Listenin' Shack I (100 R / 10 P—the only Tier I listening post armed with a gun) and steady Waaagh! Banners. Fire Beastly Intervention right before deploying Mounted Beastboss on Squigosaur (18 W) + Feral Intervention, then upgrade Power Nodes and transition into two Gunwagons plus a repairing Mekboy.

Opener 2: Boyz Fort Stormboyz & 2:14 Flash Gitz
Against Space Marines or fortified AdMech choke maps, drop a Boyz Fort (150 R), queue More Dakka! and Ded 'Ard, open Stormboyz (~0:22) to jump enemy gunlines and bridging Relays, and hit 10 W through early skirmishes to spawn Flash Gitz (~2:14) screened by Beast Snaggas before scaling into Warboss Gorgutz (Dakka! Dakka! Dakka!) and Gunwagons.

Necrons: Power Matrix Attrition and Late-Game Inevitability
Faction Identity and Competitive Win Condition
Necrons represent Dawn of War IV's inevitable late-game attrition engine, operating on a single currency (Dominion), a territory-wide buff lattice (Power Matrix), cost-halving Power Crucibles, and zero-Dominion Resurrection Galleries. Although paper duels rank them last, top ladder streamers (including Turin, BikeRush, Faraam, and Hupsaiya) alongside casters and commentators (Indrid Casts, Yeertski) consider Necrons co-#1/#2 in live PvP because their economy matures into an overwhelming, endlessly reviving war machine—even after Hotfix 1.0.5 closed the Chronomancer invulnerability exploit.

Four principles separate elite Necron players from mid-ladder Warrior spammers. First, expand strictly at the Matrix rim, then invest in Power Crucibles: each Convergence of Dominion (7 D) generates Dominion solely from newly covered ground—rim placement (distance 58) adds +55.7% fresh surface (~3–4 D/min, repaying itself in ~2 minutes), whereas overlapping wastes Dominion. Rush Tomb Citadel II (15 D) to queue free Relentless Expansion (150s: +50% Matrix radius = +125% area), and after 4–5 Convergences, secure two Power Nodes and stack Power Crucibles (10 D each): 2 Nodes + 5–6 Crucibles cuts ALL unit and structure prices by 30–35%, and 3 Nodes + 7 Crucibles hits the -50% discount cap (Warriors drop from 12 D to 6 D; Monoliths from 120 D to 60 D). Second, avoid the "Warrior soft lock" and split disposable from protected squads: Necron auto-reinforcement is free and cannot be turned off, so over-producing Speed 2.3 Warriors before Power Crucibles locks your upkeep and feeds enemy veterancy. Because Resurrection Galleries revive destroyed squads map-wide for 0 Dominion—but strip all paid wargear and veterancy—build Galleries in a safe ring around your Citadel, rally them into the Tomb Citadel so revived squads exit forward Tomb Pylons (built by sacrificing 25 D Canoptek Spyders), and assign un-upgraded disposable squads (Scarabs, Deathmarks, base Warriors, base Lychguard) to Galleries while protecting upgraded Immortals, Wraiths, Commanders, and the 4 un-revivable heavies (Triarch Stalker, Doomstalker, Monolith, Void Dragon).

Third, abuse Sentry Pylon teleports and fight on your Power Matrix: your two starting Sentry Pylons (2,500 HP) can teleport anywhere you have vision (R)—even off the Power Matrix—enabling aggressive midfield denial or instant raid defense, as popularized by HelpingHans. Because Necrons gain 0% directional cover while enjoying +20% damage, -20% attack interval, and rapid regeneration on the Matrix, drag every major battle onto your green lattice. Fourth, protect slow squads with Translocation Science: although some early strategy wikis claim Necrons cannot retreat, data-mined unit files confirm standard Necron squads do possess Retreat and only Skorpekh Lord Ahmnok is locked out of retreating via Murderous Reanimation. Even so, Speed 2.3 Warriors are trivially surrounded off the Matrix; hold 5 CP Translocation Science (teleports a radius-20 cluster / up to 5 units to any visible location) both to extract trapped Immortals and to threaten game-ending HQ snipes.

Necron Commanders and Matchup-Specific Wargear
Commander (Tier & Cost)    Stats & Attach Bonus    Best Matchup & Squad Pairing    Core Competitive Wargear Loadout    Unique Stratagem & Timing Window
Chronomancer Thothmek (A/S Tier · 45 D)

2,000 HP · Arm 6 · 40% Invuln · Channel Aeonstave (1,120 AP 7 dmg + -95% speed & -4 AP) · Timesplitter Mantle (Invuln save, nerfed in 1.0.5)

All matchups (Standard Macro Pick). Attach to Immortals, Warriors, or Lychguard

Backline Raid (Most Used): Photonic Transubjector (10 D, decoy) + Dimensional Sanctum (15 D, teleport) + Canoptek Vault Protocols (30 D, vet-scaled Canoptek summon). Rifle Line (vs. SM/AdMech): Chronometron (20 D, ranged freeze bubble) + Reanimation Crypts (10 D, faster Galleries) + Cynosure of Eradication (15 D, Matrix dmg). Melee Anchor (vs. Orks/Outriders): Metalodermal Tesla Weave (15 D, auto-cast AoE) + Autodivinator (15 D, CP/Invuln)

Remastered Efficiency (6 CP, 200s CD): Cuts ALL production and Resurrection Gallery timers by -50% for 60s (revives Warriors/Immortals in 12.5s for 0 D)

Skorpekh Lord Ahmnok (B/A Tier · 60 D)

2,200 HP · Arm 7 · 15% Invuln · AP 8 gun · Murderous Reanimation (+8% HP/5s, CANNOT RETREAT)

vs. Greedy AdMech / Fast Dive. Attach to Skorpekh Destroyers or solo raid

Mandatory Survival: Protocol of the Eternal Revenant (27 D, auto-teleports to Citadel at low HP). Infantry Reaper (vs. SM/Orks/AdMech): Twin Flensing Claws (15 D, AP 6 bleed) + Interdimensional Oubliette (50 D, drops a 2,550-HP Skorpekh Destroyer squad every 120s). Tank Diver: Hyperphase Blade (24 D, AP 7 anti-vehicle) + Eternal Madness (14 D, berserk). Budget Early Cleave: Twin Hyperphase Harvesters (8 D, 92 DPS AoE)

Solar Pulse (3 CP, 180s CD): Global -30% enemy damage AND 100% cover negation for 20s—wrecks SM and AdMech cover gunlines

Necron Unit Wargear Guide
Unit (Base Cost · Tier)    Priority Wargear / Swap (Cost)    Buy Against Whom & Why    Skip / Trap Warning
Immortals (20 D · S)

Default Gauss Blaster (AP 6, Range 60) vs. Tesla Carbines (8 D, permanent swap) + Undying Legions I/II (5 D / 8 D)

Best all-round Necron unit (Speed 5.5, 2,000 HP). Keep Gauss Blasters vs. Space Marines, vehicles, and heavy armour; buy Tesla Carbines ONLY vs. Ork/Skitarii light swarms

Tesla swap is permanent and ineffective vs. vehicles; keep upgraded 10-model squads alive so they don't lose gear on revive

Canoptek Spyder (25 D · S)

Swarm Fabrication (15 D, spawns Scarabs every 90s) + Combat Protocols (10 D, ranged attack)

Sacrifice your first Spyder for a flanking Tomb Pylon (repays 25 D in ~2.9 min + forward Reserve gate); upgrade combat Spyders for sustained Scarab harassment

Avoid cancelling a Spyder Tomb Pylon morph on uneven terrain (known crash bug in launch build)

Canoptek Wraiths (55 D · S)

Particle Caster (3 D, AP 4) OR Transdimensional Beamer (7 D, AP 8) + Undying Legions I (15 D, Citadel III, +800 HP)

All matchups: Speed 7.5, 40% Invuln Save, AP 7 claws, obstacle-phasing dive. Take Particle Caster vs. Skitarii/Orks; Transdimensional Beamer vs. SM elites/armour

Wait for Power Crucible discounts (36–42 D) before massing; queue Nanoassembly Protocols (+2 Armour to 8)

Deathmarks (30 D · A/S)

Zero paid wargear (built-in teleport, Range 90)

vs. Space Marines & AdMech: Matches Eliminator range (90), outranges turrets & listening posts, snipes Marines/Datasmiths, and loses zero wargear on Gallery revive (50s / -32s extra loss)

Pair with Immortals (zero-Warrior comp) to overwhelm Space Marines

Necron Warriors (12 D · A)

Gauss Reapers (7 D, 5s) + Undying Legions I & II (4 D each, Citadel II/III)

Leave un-upgraded on Gallery-disposable frontline waves; buy Gauss Reapers (lifts vehicle rating 40–70 → 70–90) + Undying Legions ONLY on surviving Matrix anchor squads

Never chase fast units off the Matrix (Speed 2.3); do not spam before Power Crucibles

Canoptek Scarabs (6 D · A)

Undying Legions I & II (extra models)

Open 2–3 squads to contest points and pin enemy shooters in melee; assign to your first Gallery (20s revive) early

Buy Undying Legions only if preserving them—revived Scarabs drop upgrades

Skorpekh Destroyers (40 D · B)

Hyperphase Reap-Blade (AP 8, 1,800/min) + Undying Legions I & II

Keep default Threshers vs. massed infantry (Orks/Skitarii); buy Reap-Blade once Armour 7+ targets (Bladeguard, Terminators, Kastelans, vehicles) arrive

Three models melt under focused fire; pair with Solar Pulse cover-strip and Ahmnok

Lychguards (50 D · B)

Undying Legions I (5 D, +2 models) & II (10 D, +3 models)

Durable Armour 6 melee wall (2,750 HP) vs. Ork Snaggas/Outriders/Ruststalkers; leave un-upgraded as disposable Gallery blockers, or max out under Chronomancer

Expensive at full 50 D—far better at 28–35 D after Crucibles

Lokhust Heavy Destroyer (60 D · B → S at ≤30 D)

Default Enmitic Exterminator (AP 9) vs. Gauss Destructor (20 D; 15 D to swap back)

Keep Enmitic Exterminator (Range 65, high fire rate) vs. infantry/elites; swap to Gauss Destructor vs. heavy tank armies (SM Repulsors/Gladiators, AdMech Skorpius/Knight, Ork Gunwagons)

Skip at full 60 D (3× Immortals outvalue it); spikes to S-tier once Crucibles push it under 35 D

Triarch Stalker (45 D · C/B)

Toggle Heat Ray (Dispersed/Focused) vs. Twin Heavy Gauss Cannon (15 D, AP 10, Range 60)

Swiss Army walker: Dispersed Heat Ray clears infantry/cover, Focused (118 DPS AP 8) melts elites; buy Twin Heavy Gauss Cannon vs. Armour 8–10 vehicles

Cannot be resurrected by Galleries; pull onto Matrix for 20 HP/s Necrodermis regen

Doomstalker / Monolith / Void Dragon (110 / 120 / 150 D · Citadel IV)

Monolith has 60s Translocation teleport + mobile Reserve gate; Void Dragon has Matter Absorption vehicle drain

Build ONLY after 2+ Power Nodes & 5–6 Crucibles (-30% to -50% cost). Doomstalker (Arm 9, Range 70) vs. tanks; Monolith (Arm 10, 7,000 HP) for forward Reserve assaults; Void Dragon (10,000 HP, AP 10) hard-counters vehicle-heavy armies

None can be resurrected; never rush Citadel IV before stabilizing your mid-game

Necron Free Research and Core Openers
At 0:00, click your Tomb Citadel and queue Engrammatic Imprinting (120s: +25% Warrior damage) → Territorial Imperative (120s: +25% Protocol Relay damage). The instant Tomb Citadel II finishes, queue Relentless Expansion (150s: +50% Matrix radius) → Superior Necrodermis (150s: -25% AoE damage taken—essential vs. Rad-Bombardment, Cluster Bombs, and Rok Drops) → Undying Legions (180s: Vet 1 start for all produced and revived squads) and Rapid Reanimation (+60% multi-loss Gallery speed). At the Canoptek Foundry, queue Nanoassembly Protocols (150s: +2 Armour on Scarabs, Wraiths, Spyders, Doomstalkers) and Accelerated Wakening (-25% build time); at the Destroyer Crypt, queue Relentless Onslaught (+1 HP/s melee regen) and Oblivion's Call (-25% build time).

Opener 1: Multi-Scarab Matrix Boom into Immortals & Spyder Pylon (Universal Standard)
Recommended by WintergamingTV and BlueInferno, this build queues free researches at 0:00, trains 2–3 total Canoptek Scarabs (6 D each) to contest points and harass, and chains Convergences of Dominion (7 D) strictly on the rim until reaching 40–50 D/min. Upgrade Tomb Citadel II (15 D, ~1:34 on dow4tactics.wiki timings), start Relentless Expansion, deploy Immortals (~2:51) while building Power Crucibles on two Power Nodes, add a Resurrection Gallery (25 D, ~4:05) plus Canoptek Foundry, and morph a Canoptek Spyder into a flanking Tomb Pylon (~4:54).

Opener 2: Fast Citadel II Skorpekh Dive (vs. Greedy AdMech)
Place two Convergences at 0:00, rush Tomb Citadel II (~0:43) into a Destroyer Crypt (~1:52), and hit with Skorpekh Destroyers (~3:04 queued / 3:44 fielded) plus Skorpekh Lord Ahmnok (Solar Pulse + Eternal Revenant) to punish fast Noosphere tech before Lv 5 Kastelans or Ironstriders stabilize. (Avoid the "Highway Necron" cheese—stringing Convergences in a straight line to drop a midfield Spyder Pylon—against strong scouts; if held by Ork Deffkoptas + Wurrboys or Space Marine bunkers, the over-investment cannot recover.)

Adeptus Mechanicus: Noosphere Scaling and Combined-Arms Dominance
Faction Identity and Competitive Win Condition
Making their series debut in Dawn of War IV, the Adeptus Mechanicus sit at #1 on the launch competitive ladder, driven to undefeated runs by StarCraft II and Age of Empires IV pros including LucifroN7 (13–0 on Twitch), uThermal, VortiX, and VulcanHDGaming. Even after Hotfix 1.0.5 eliminated unkillable Skitarii Marshal DR stacking and cut Litany of the Electromancer's damage against vehicles and structures, AdMech's combined macro scaling and tempo remains unmatched.

Four systems make Adeptus Mechanicus tick at top MMR. First, Noosphere Network dual-discount scaling (Levels 1–15) rewards tight connected base-building: linked structures add Network Points (NP) up to Lv 15 (62 NP), delivering +15% unit damage inside the network, +10% to +150% structure HP, -3% to -56% DR, and two discount columns—Altar/Cult units fall -5% per level up to -70% at Lv 15 (Skitarii Vanguards drop from 100 R → 75 R at Lv 5 → 50 R at Lv 10 → 31 R at Lv 15), while War Cohort Armoury vehicles fall -5% at Lv 5, -15% at Lv 7, -30% at Lv 10, and -60% at Lv 15. Critical tech gates sit at Lv 2 (10 NP) for core researches, Lv 4 (18 NP) for Corpuscarii Electro-Priests, Plasma Calivers, Transuranic Arquebuses, and Autosermon of Deployment (-20% Supply Cost on ALL units—the only upkeep-reduction tech in DoW4), Lv 5 (22 NP) for Ironstriders, Kastelans, and War Cohort Armoury, Lv 7 (30 NP) for Skorpius Disintegrators, and Lv 9 (38 NP) for Void Shield Generators, Drop Keeps, and the 22 CP Knight Castellan.

Second, avoid the 50 R Cogitator Relay trap—climb with Altars and Emanatus bunkers: un-upgraded Cogitator Relays charge a steep 50 R per NP (+1 NP, 1,600 HP, zero combat value). Dropping two 85 R War Cohort Altars at 0:00 (+3 NP each = 28.3 R/NP) reaches Lv 1 immediately while doubling Skitarii production, and 45 R / 10 P Emanatus Field Generators (+2 NP = 22.5 R + 5 P/NP) create 4,500-HP directional bunkers blocking 100% of frontal ranged damage. Use Cogitator Relays only to bridge 50-range gaps or after Optimised Fabrication (Lv 2, 120s) halves Relays to 25 R and discounts bunkers, turrets, and Void Shields by 25%, and always build redundant mesh connections so losing one Relay cannot drop you below 22 NP and lock Lv 5 queues. Third, exploit Auger Vision and 7-second Shroudpsalm cycling: Dominus Forgeshrine projects +200 Fog-of-War Auger Vision (+75% via free 90s Scriptural Prognosis), revealing enemy builds risk-free, while 3 CP Shroudpsalm grants -30% incoming damage for 15 seconds on a 7-second cooldown for 100% defensive uptime. Fourth, plan around the 10-second Power Node delay and Datasmith safety: AdMech waits 25 seconds total (15s cap + 10s initialization—5s longer than SM/Orks) before building Thermic Plasma Regulators, so train a 2nd Datasmith early and queue Battle Codifier I at 0:00 (120s: free, instant replacement Datasmiths).

Adeptus Mechanicus Commanders and Matchup-Specific Wargear
Commander (Tier & Cost)    Stats & Attach Bonus    Best Matchup & Squad Pairing    Core Competitive Wargear Loadout    Unique Stratagem & Post-1.0.5 Notes
Skitarii Marshal Sek-Ix-23 (S Tier · 370 R / 30 P)

1,970 HP (3 models) · Arm 4 · 20% Invuln · Speed 7.5 · Control Edict (3 charges, 2s CD: +3 Armour, +3 AP, +fire rate for 30s) · Servo-Skull Uplink

All matchups (Best AdMech leader). Attach to Skitarii Vanguards, Rangers, or Corpuscarii

vs. Heavy Armour / SM / Necrons: Plasma Caliver (150 R / 35 P, 55.65 DPS AP 6) + Directed Binharic Entanglement (90 R / 15 P, grants +2 AP + dmg/DR; fixed in 1.0.5) + Multi-Tasking Cortex (130 R / 5 P, +2 Control Edict charges). vs. Infantry / Orks / Mirror: Arc Rifle (120 R / 20 P, 36.6 DPS Range 60) or Taser Goad / Phosphor Pistol (100 R) + Cantic Thrallnet (80 R / 10 P, AoE dmg/DR aura, DR tuned in 1.0.5) + Hardened Commander (150 R, +2 models; watch AoE) or Battlefield Processing Cortex (100 R, +33% XP, bug fixed in 1.0.5)

Rapid Fortification Assembly (6 CP, 240s CD): Drops 1× Cognis Weapon Platform + 1× Kataphron Breacher squad (390 R / 35 P instant value) onto contested ground

Technoarcheologist Potentia-Delta-9 (C/B Tier · 400 R / 35 P)

2,200 HP · Arm 4 · Omniscanner (+weapon range for attached unit) · Infoslave Skull (400-range recon & stealth reveal)

vs. All-In Melee Dives (Orks/Outriders) or Stealth (SM/Mirror). Attach to Kataphron Destroyers or Corpuscarii

vs. Heavy Armour/Necrons/SM: Plasma Caliver (150 R / 10 P) + Cognis Flamer (70 R / 20 P, cover bypass) + Voltagheist Shock (100 R / 25 P, stuns vehicles). vs. Orks: Phosphor Blaster (160 R / 20 P, AoE) + Cognis Flamer or Master of Machines (50 R / 20 P, repairs vehicles/structures). Melee Counter: Mechadendrites (150 R) + Servo-Arc Claw (100 R) + Self-Repair Mechanisms (100 R / 30 P)

Litany of the Electromancer (5 CP, 240s CD): Global -50% incoming damage for 20s + AP 6 arc burn around all squads. (Hotfix 1.0.5 heavily nerfed its vehicle/structure damage, but the 20s -50% DR still counters melee dives)

Adeptus Mechanicus Unit and Structure Wargear Guide
Unit / Structure (Base Cost · Tier)    Priority Wargear / Swap (Cost)    Buy Against Whom & Why    Skip / Trap Warning
Sicarian Ruststalkers (240 R / 18 P → 180 R / 14 P Lv 5 · S)

Force Augmentation I (50 R / 5 P, +2 models) & II (70 R / 10 P, +3 models)

All early-mid matchups (especially vs. Necrons & SM): Speed 7.5, Stealth, 117 DPS at AP 6 shreds Warriors, Immortals, Scarabs, and SM infantry

Fall off late against Bladeguard, Meganobz, Gladiator Reapers, and full Necron battle lines—repurpose to screen Kastelans late

Kastelan Robot Maniple (400 R / 50 P → 300 R / 38 P Lv 5 · S)

Attach Datasmith w/ Doctrina Wafer Exchange (60 R) + Heavy Phosphor Blaster (60 R / 5 P, AP 8, Range 65) + Force Augmentation I & II (90 R / 5 P each, +1,100 HP / +1 robot at Lv 6)

Core mid-late carry: Toggle Protector Protocol (planted firing mode) for massive DPS. Keep default Incendine Combustor (AP 5 flamer) vs. Ork/Warrior/Skitarii swarms; buy Heavy Phosphor Blasters vs. SM, vehicles, and long-range duels

Cannot fight in melee and carry Vehicle armour class (lascannons hit ×1.5); screen with Ruststalkers/Electro-Priests and un-plant to dodge Gravity Pulse / Orbital Bombardment

Skorpius Disintegrator (620 R / 110 P → 527 R / 94 P Lv 7 · S)

Default Ferrumite Cannon (AP 10, Range 70, 137.3 DPS) vs. Belleros Energy Cannon (30 R / 20 P, Range 50–110 artillery)

Keep Ferrumite Cannon (plus auto Disruptor Missiles) vs. vehicles, structures, SM tanks, Monoliths, and Gunwagons. Swap to Belleros (AP 8–9 AoE artillery) vs. static Necron Warrior/Immortal bricks, Ork mobs, and AdMech mirrors

Stacks with Lv 6 Auto-Divinatory Targeting (+15%) + Inloaded Lethality (+10%) + Noosphere (+15%) for huge siege output

Skitarii Vanguards (100 R → 50 R Lv 10 · A/S)

Plasma Calivers (20 R / 2 P, up to 3 at Lv 4) + Force Augmentation I & II (70 R each)

Every matchup: Speed 7.5 cappers whose attacks reduce target Armour, amplifying your entire army's DPS (especially Ruststalkers & Electro-Priests); Plasma Calivers spike squad output sharply

Fragile (Armour 2, 15% Invuln); garrison in Emanatus bunkers or retreat before heavy blast strikes

Corpuscarii Electro-Priests (250 R / 20 P, Lv 4 · A/S)

Force Augmentation I (70 R / 5 P, +2 models) & II (90 R / 10 P, +3 models)

#1 counter to Necron Warrior/Immortal/Lychguard bricks and heavy blobs: 67.37 DPS at AP 7, splash AoE, and strips enemy Armour; 4 upgraded squads erase Necron lines

Very slow and short range (35)—march behind Vanguards/tanks, never chase side points

Kataphron Destroyers (190 R / 15 P · A)

Plasma Culverins (20 R, AP 6) OR Cognis Flamers (20 R, AP 2, cover-negate) + Force Augmentation I/II (70 / 100 R)

One purchase arms all models: Take Plasma Culverins vs. SM, Necrons, and heavy armour; Cognis Flamers vs. Ork hordes, SM cover, and AdMech mirror bunkers

Superior deathball core over Breachers; pair behind Vanguards or with Technoarcheologist's Omniscanner

Skitarii Rangers (100 R · B/A)

Transuranic Arquebus (20 R / 1 P, up to 3 at Lv 4, Range 70, AP 3) + Force Augmentation I/II (70 R each)

Garrison inside Emanatus Field Generators (+25% damage with Bulwark Imperative); cheap Range 70 Arquebuses poke vehicles and outrange early infantry

Slow (5.5) and fragile in melee—evacuate bunkers before destruction or enemy flamers

Ironstrider Ballistarius (370 R / 30 P → 278 R / 23 P Lv 5 · B/A)

Default Twin Cognis Autocannon (AP 7, Range 70) vs. Twin Cognis Lascannon (80 R / 15 P)

Keep Autocannon (58.3 DPS) vs. infantry, Orks, and AdMech mirrors (snipes Emanatus bunkers); swap to Lascannons vs. SM Gladiators/Dreadnoughts, Ork Gunwagons, Necron walkers

Queue Lv 6 Hardened Machine Spirit if massing Ironstriders

Onager Dunecrawler (550 R / 60 P → 523 R / 57 P Lv 5 · B)

Default Eradication Beamer (AP 8) vs. Daedalus Missile Launcher (40 R / 5 P, AP 8–9 AoE) vs. Neutron Laser (40 R / 15 P)

Eradication Beamer vs. heavy infantry; Daedalus Missiles (Range 65) as the safest all-round AoE pick; Neutron Laser vs. heavy tanks/super-heavies

Cannot fight in melee—screen constantly against Outriders, Squighogs, and Skorpekhs

Kataphron Breachers (190 R / 15 P · C)

Torsion Cannon / Hydraulic Claw (25 R, up to 3 slots)

Niche melee-bouncer / choke blocker (or free via Marshal's 6 CP Rapid Fortification Assembly); keep at 3 models w/ 3 Torsion Cannons to maintain full range

Outclassed by Destroyers/Corpuscarii for general army production

Knight Castellan (1,000 R / 380 P Drop Keep OR 22 CP Lv 9 · B/S)

Built-in Supercharge Plasma Decimator (25s AoE) & Shieldbreaker Missiles (90s anti-vehicle/elite)

Late-game siege breaker (7,000 HP, Armour 10, AP 10); prefer calling it via 22 CP Cog-Bound Alliance rather than paying 380 Power unless floating bank

Requires maintaining Noosphere Lv 9 (38 NP); protect bridging Relays

Emanatus / Void Shield / Cognis Platform (45 / 425 / 200 R)

Cognis Platform swaps: Lascannons (50 R / 20 P), Plasma Culverins (100 R / 10 P), Flamers (150 R / 5 P)

Emanatus Field Generator (S Tier) anchors chokes & adds +2 NP; Void Shield Generator (Lv 9, A Tier, 319 R w/ Optimised Fab.) absorbs ranged fire vs. Necrons/SM

Skip Cognis Platforms (C Tier) early unless deployed free via Rapid Fortification Assembly; pull garrisons out of Emanatus vs. flamers

Adeptus Mechanicus Free Research and Core Openers
Queue Battle Codifier I (Forgeshrine, 0:00, 120s: free/instant replacement Datasmiths) and Scriptural Prognosis (90s: +75% Auger Vision—mandatory in mirrors and vs. Space Marine stealth) immediately. At Lv 2, run Optimised Fabrication (Forgeshrine, 120s: -50% Relay cost, -25% fortifications), Inloaded Lethality (Altar, 90s: +10% Altar/Armoury damage), Canticles of Battle (Cult, +10% Cult damage), and Battle Maniple Mobilisation. At Lv 4, rush Autosermon of Deployment (180s: -20% Supply Cost on all units), Bulwark Imperative (+25% cover/garrison damage), and Electromartyrs (+25% Corpuscarii HP). At Lv 6, prioritize Maniple Expansion (3rd Kastelan), Auto-Divinatory Targeting (+15% Onager/Skorpius damage), and Repair Protocols.

Opener 1: Ranked Dual-Altar Noosphere Tempo (Universal Meta)
Widely executed by VortiX, uThermal, and Dawn Of War Central, this opener trains a second Datasmith at 0:00 and drops two 85 R War Cohort Altars linked to your Forgeshrine (hitting Lv 1 by 0:20). Queue 3 additional Skitarii Vanguards (5 total) to flood the map and secure two Power Nodes, place a forward Emanatus Field Generator (~0:47), start Sicarian Ruststalkers (~1:20) from the second Altar, upgrade safe Sensorium I (150 R / 10 P) plus Thermic Plasma Regulators, and bridge to Lv 5 (22 NP) via an Omnissian Cult (~3:28) and bunkers to field a discounted 278 R Ironstrider (~4:08) or 300 R Kastelans (~4:00) backed by Skitarii Marshal.

Opener 2: Anti-Necron Omnissian Cult Wall
Against Necrons, open an Omnissian Cult with Plasma Culverin Kataphron Destroyers, push Lv 4 for Corpuscarii Electro-Priests (~2:41) plus Electromartyrs, hit Lv 5 (~3:12) for a Kastelan Robot Maniple attached to a Datasmith (Doctrina Wafer Exchange), and scale to Lv 7 for Skorpius Disintegrators (~5:22).

Complete Competitive Matchup and Counter-Strategy Playbook
At high MMR, matches are decided in the first 3 minutes by scouting your opponent's exact opener, tracking their earliest threat arrival, and shutting down their economic engine before it compounds. The interactive tactical command center below stacks the earliest engine-simulated Threat Arrival Clock (0:00–6:00) from dow4tactics.wiki directly above the full 16-Matchup Counter Matrix.

Universal Blueprint: How to Beat Every Faction and Counter Launch Cheeses
Regardless of which army you pilot, four universal disruption rules neutralize each opponent's core win condition.

How to Beat Adeptus Mechanicus
Never fire direct bolters or rifles into the front of an Emanatus Field Generator (0% damage to the garrisoned squad); wrap around the 50%-damage rear arc or bring flamers (Incendium Cannon, Hand Flamers, Kombi-Skorchas, Burnas), which bypass 85% to 100% of garrison protection. Prioritize sniping exposed 50 R Cogitator Relays (1,600 HP) and Thermic Plasma Regulators (2,000 HP, Armour 3) to knock the opponent below Lv 5 (22 NP) or Lv 7 (30 NP), immediately locking Ironstriders, Kastelans, and Skorpius tanks. Hunt exposed Datasmiths before they complete repairs, bait 5 CP Litany of the Electromancer (20s -50% DR) and retreat to re-engage during its 240s cooldown, and drain late Void Shield domes with sustained fire or rear flanks rather than trickling squads into them.

How to Beat Necrons
Refuse every stand-up brawl inside their radius-60 Power Matrix (+20% Necron damage, -20% attack interval, rapid regen). Exploit Speed 2.3 Warriors and 0% directional cover by split-pushing multiple lanes, kiting, and locking Necron gunlines in sticky melee. Destroy outer 7 D Convergences (1,800 HP, Armour 4), Power Crucibles (2,000 HP, Armour 3—never allow two fully upgraded Power Nodes for -30% to -50% discounts), and exposed Resurrection Galleries (2,500 HP, instantly wiping every squad awaiting revival inside). In Annihilation, always build a hidden backup HQ structure once Necrons reach mid-game; if they commit 5 CP Translocation Science (240s CD) to base-snipe your main HQ, counter-blitz their undefended Tomb Citadel to win the base race.

How to Beat Space Marines
Space Marines collapse economically when you force expensive per-model losses (113 R per Outrider, 125 R per Bladeguard) and deny Power Nodes. Scout at 0:50: double Power Generators without a Chapel Barracks confirms a 2:53 Outrider Rush (pre-wall with melee/anti-armour), while skipped Requisition post upgrades reveal a Hammerfall Bunker Drop (450 R / 80 P)—denying their Power Nodes completely stalls the bunker. Focus down any Thunderhawk Relay (150 R / 15 P, 3,000 HP) on sight—destroying a loaded Relay wipes up to three elite squads at once. Spread engagements across multiple lanes so their compact army cannot cover every point.

How to Beat Orks
Starve early Waaagh! milestones: feeding careless models in the first 2 minutes hands Orks their +6.0 W burst (1,700 damage) for 2:14 Flash Gitz, 2:16 Squighogs, and 18 W Commanders. Take short, decisive fights from directional cover (50% frontal DR) using anti-infantry weapons to erase squads cleanly, and disengage before prolonged brawls charge their Waaagh! meter. Never leave undefended shrines or bunkers where expendable Boyz can farm Waaagh!, snipe unguarded 150 R Generatas, and focus down Wurrboys and repairing Mekboys first.

Space Marines Matchup Playbooks
Space Marines vs. Orks (Skill-Favored Early / Unfavored in Long Brawls)
Scout the Ork natural before 0:45 with your starting Infiltrator: 3 Gretchin plus a Beast Snagga Hut confirms 2:16 Squighogs, whereas a Boyz Fort plus Banner signals 0:22 Stormboyz and 2:14 Flash Gitz. Never open 4× Infiltrators. Open Chapel Barracks (Enhanced Physiology → Armour 6 Intercessors with Auto Bolt Rifles and Hand Flamer) plus Assault Intercessors (Jump Packs + Hand Flamer) into Bladeguard Veterans—ranked players' premier melee answer to Beast Snaggas. Transition into Eradicators or a Gladiator Valiant once Gunwagons deploy, and keep Macro Plasma on Repulsors. Hold 4 CP Angels of Death for Mounted Guzcutta's Feral Intervention dive, or 7 CP Cluster Bombs for clumped Flash Gitz, and avoid dropping Hammerfall Bunkers where Boyz can farm Waaagh!.

Space Marines vs. Necrons (Unfavored Late — Must Win Minutes 0–8)
Ranked competitors rate this heavily Necron-favored past minute 10. Count Convergences at 0:30: two Convergences and two Scarabs exposes a 0:43 Citadel II → 3:04 Skorpekh rush, while three Scarabs and Warriors signals standard Immortals/Tomb Pylon. Open Double Infiltrators (kept together early to beat Scarabs) into Chaplain Ezrael + Speed 16 Outriders (~2:53) to hunt outer Convergences and Power Crucibles—Scarabs cannot lock down bikes, and Outriders punish slow Warriors outside the Matrix. Alternatively, drop an aggressive Hammerfall Bunker on the Necrons' second Power Node after your second squad to deny cost-halving (Warriors cannot shoot through a Hammerfall Bunker). Pair Bladeguard Veterans (crushes Skorpekhs), Assault Intercessors (Jump Packs + Hand Flamers), Intercessors (Stalkers + Grenade Launchers), and Eliminators (outrange Sentry Pylons) or Terminators with Assault Cannons. Farm resurrected Necrons for Veterancy while cycling damaged Marines through a Thunderhawk Relay, and hold 4 CP Angels of Death for Solar Pulse.

Space Marines vs. Adeptus Mechanicus (Unfavored — Must Disrupt Network Early)
Scout whether AdMech opens dual Altars (fast Skitarii/Ruststalkers/Lv 5 Ironstriders) or an Omnissian Cult (0:25 Kataphrons). Counter with either Double Infiltrator → Chaplain + Outriders to snipe bridging 50 R Cogitator Relays and Power Nodes, or Triple Intercessors with Hand Flamers and Grenade Launchers positioned in a triangle spread (so Ruststalkers cannot tie up every squad simultaneously) backed by an Invictor Warsuit (retain the Incendium Flamer vs. Emanatus bunkers; swap to Autocannons vs. open gunlines). Use Infiltrator vision to drop Reserve Heavy Melta Eradicators onto enemy Power Nodes and Sensoriums, and bait 5 CP Litany of the Electromancer with an Outrider poke before retreating (R) and punishing its 240s cooldown.

Space Marines Mirror (SM vs. SM)
Mobility and free squad sustain decide Space Marine mirrors. Racing Armoury Outriders (~2:53 queued / 3:13 fielded) to contest the rival Power Node before 5:43 Sanctum Eradicators arrive seizes initiative, while landing the first Thunderhawk Relay (150 R / 15 P) wins attrition by refilling expensive infantry (125 R Bladeguard, 113 R Eradicators, and Terminators) and single walkers for 0 R while you manually reinforce Outriders. Equip Intercessors with Stalker Bolt Rifles and Thunder Hammers, convert Gladiators to Valiant Pattern, put Heavy Laser Destroyers on Repulsors, and buy Multi-Spectrum Array on Captain Cyrus to win stealth duels and spot early Hammerfall Bunker rushes.

Orks Matchup Playbooks
Orks vs. Space Marines (Skill-Dependent / Mid-Game Favored)
Scout before 1:00: two Power Generators with no Chapel Barracks by 0:20 guarantees 2:53 Outriders, while a 3:00 Sanctum signals 4:35 Bladeguard Veterans. Open Beast Snagga Boyz (~0:35, upgrading Thump Guns + Monster Hunterz +4 AP early) alongside Squighog Boyz raiding Power Nodes, or open Boyz Fort → Stormboyz + 2:14 Flash Gitz. Field 2–3 Wurrboys at 18 W (Bitin' Jawz deletes Space Marine squads) and trigger 20 W Dakka! Dakka! Dakka! on Flash Gitz to shred Armour 7 Bladeguard before contact. Drop 10 W / 18 W Intervention squads onto unguarded Auspex Shrines, drag Marines into sprawling brawls away from Hammerfall Bunkers, and never feed AP 1 Slugga Boyz into Armour 6 Intercessors or Bladeguard.

Orks vs. Necrons (Favored on Open Maps / Tough on Chokes)
Gretchin reach midfield 20 seconds ahead of Scarabs—scout whether Necrons build a 1:52 Destroyer Crypt or 4:05 Resurrection Gallery. Open 3 Gretchin → Beast Snagga Hut → Beast Snagga Boyz (~0:35) + Squighog Boyz (~2:16), planting a Waaagh! Banner on every captured point so Scarabs cannot decap you. Split-push outer Convergences and prioritize raiding Power Crucibles (2,000 HP, Armour 3) so Necrons never hit -30% discounts. Use 50 R / 25 P Bomb Squig Hordes and 2 Wurrboys to delete clumped Speed 2.3 Warriors, fly Deffkoptas (~3:18) to snipe Resurrection Galleries and shatter Highway rushes, and execute the Beastly → Feral Intervention double-drop when mounting Guzcutta at 18 W. Close the game on your 70 Waaagh! push with Gunwagons (Killkannon vs. Warriors; Zzap Gun vs. Monoliths) before Citadel IV lands.

Orks vs. Adeptus Mechanicus (Unfavored — Toughest Ork Matchup)
Scout the bridging Cogitator Relay (50 R, 1,600 HP) or Thermic Plasma Regulators linking their forward Sensorium to their Forgeshrine. Open 0:22 Stormboyz Cliff Raiders (Ded 'Ard +2 Armour) into 3:18 Deffkoptas (or 2:16 Squighogs on open maps) to bypass Emanatus frontal shields, tie up Skitarii gunlines, and sever bridging Relays. Never charge Squighogs head-on into an Emanatus bunker screened by Cognis Lascannons—flank the 50%-damage rear arc, bring Kombi-Skorcha Meganobz or Twin Big Shoota / Kustom Shokk Rifle Gorgutz, or drop 28 W Rok Drop (AP 10, radius 30) straight onto their Relay spine. Retreat immediately when AdMech pops 5 CP Litany of the Electromancer, re-dive during its 240s cooldown, and deploy Flash Gitz to shred Ironstriders, Onagers, and Kastelans.

Orks Mirror (ORK vs. ORK)
Open 0:35 Beast Snagga Boyz ('Arder Armour → Armour 4, 3,000 HP), which outvalue Slugga/Shoota openers on HP-per-Requisition and upkeep. Race 7 W for 20 R Thump Guns, then 18 W Mounted Squigosaur plus 28 W Monster Hunterz (+4 AP) to swing Squighog clashes. Mid-to-late game, Kombi-Skorcha Meganobz and Killkannon Gunwagons clear opposing mobs while Flash Gitz destroy rival Gunwagons; monitor upkeep strictly once both players hit 70 Waaagh!.

Necrons Matchup Playbooks
Necrons vs. Space Marines (Heavily Necron-Favored After Minute 6)
Send one 6 D Scarab swarm past midfield at 0:40: spotting double Power Generators at 0:50 without a Chapel Barracks confirms 2:53 Outriders, so hold your first 2:51 Immortals (Gauss Blasters, AP 6) near outer Convergences and teleport your starting Sentry Pylons (R) onto raiding bikes. Pivot into the Immortals + Range-90 Deathmarks (zero-Warrior) core backed by Resurrection Galleries, widely regarded by high-MMR players as Space Marines' toughest hurdle. Deploy Canoptek Wraiths (Transdimensional Beamer) to dive Eliminators/Eradicators and Lokhust Heavy Destroyers (Gauss Destructor) or Triarch Stalker (Twin Heavy Gauss) against Gladiators/Repulsors. Cast 3 CP Solar Pulse to strip Marine cover, 5 CP Translocation Science to rescue trapped squads, and Chronomancer's Channel Aeonstave (-95% speed) to freeze Outrider charges; never queue Destroyer Crypt before Citadel II finishes or overlap Convergences at distance 30 instead of rim distance 58.

Necrons vs. Orks (Favored on Chokes / Even on Open Maps)
Scout whether Orks open 3 Gretchin + Beast Snagga Hut (0:50 Snaggas + 2:16 Squighogs) or 3:18 Scrap 'Eap Deffkoptas hunting your 2,500-HP Resurrection Galleries. Counter with Chronomancer Thothmek (Tesla Weave + Cynosure of Eradication + Reanimation Crypts) into 4:05 Resurrection Galleries and an Immortal (swap to Tesla Carbines against infantry-heavy Orks; retain Gauss Blasters vs. Meganobz/Gunwagons) plus Lychguard wall. Fight strictly inside your Power Matrix (+20% damage, -20% attack interval), teleport Sentry Pylons onto Squighog raids, and fire 6 CP Remastered Efficiency (-50% production and Gallery timers for 60s) to revive wiped Warriors/Immortals in 12.5 seconds for 0 D. Focus melee squads (Snaggas/Squighogs) and Wurrboys before they tie up shooters, pin Flash Gitz with Scarabs, and never chase Speed 10 Squighogs off the Matrix with Speed 2.3 Warriors.

Necrons vs. Adeptus Mechanicus (Slight AdMech Edge — Toughest Necron Matchup)
Scout at 2:00: a second Sensorium plus third Altar without Ruststalkers reveals a greedy Lv 7 Skorpius rush vulnerable to a 0:43 Citadel II → 3:04 Skorpekh Destroyers + Ahmnok Dive. Against standard Ruststalker/Vanguard pressure, screen Warriors/Immortals with Scarabs and early Skorpekhs or Wraiths (Particle Casters), queue Superior Necrodermis (-25% AoE damage vs. Corpuscarii/Rad-Bombardment), and snipe slow Corpuscarii Electro-Priests with Deathmarks (15s kill time) and Immortals before they enter range 35. Combo 3 CP Solar Pulse (strips AdMech directional cover + -30% enemy dmg) with 9 CP Gravity Pulse (AP 9, radius 30) to obliterate stationary Kastelans in Protector Protocol. Once AdMech hits Lv 7 (30 NP), stop camping a single static Gallery—Skorpius Belleros artillery (Range 110) outranges static Warriors unless you sacrifice a 25 D Canoptek Spyder for a flanking Tomb Pylon or Translocate behind their firing line.

Necrons Mirror (NEC vs. NEC)
Hidden Power scaling decides Necron mirrors: securing a second Power Node (+15 hidden P/min) alongside 3–5 Power Crucibles (-20% to -30% Dominion cost) fields Tomb Citadel III Lychguards, Deathmarks, and Lokhust Heavy Destroyers a full minute ahead of a single-node opponent. Rush Relentless Expansion first, raid rival outer Convergences and Crucibles with Scarabs/Wraiths, and keep Immortals on Gauss Blasters (AP 6 cuts Armour 4–6 Necrons) backed by Deathmarks to win mirror range wars.

Adeptus Mechanicus Matchup Playbooks
Adeptus Mechanicus vs. Space Marines (AdMech-Favored)
Use Dominus Forgeshrine's +200 Auger Vision (Scriptural Prognosis) to spot whether Space Marines drop a 1:54 Armoury (2:53 Outriders) or a 2:41 Vanguard Attachment (3:48 Invictor / Eliminators). Open Dual 85 R Altars → 5× Skitarii Vanguards (add Plasma Calivers at Lv 4) → 1:20 Sicarian Ruststalkers to melt Infiltrators/Intercessors → 4:08 Lv 5 Ironstrider (swap to Twin Cognis Lascannons if scouting Gladiators/Dreadnoughts). Cycle 3 CP Shroudpsalm (15s -30% DR on a 7s CD) over whichever squad Outriders charge—100% uptime breaks non-flamer dives. Scale into Kataphron Destroyers (Plasma Culverins), Kastelan Robots (Heavy Phosphor Blasters), and Skorpius Disintegrators (Ferrumite Cannon) to chew through Bladeguard, Terminators, and tanks. Never leave Skitarii inside an Emanatus Field Generator when an Invictor Warsuit or Hand-Flamer Assault Intercessor closes in (flamers bypass 85–100% of bunker protection)—step out and kite with Ironstriders.

Adeptus Mechanicus vs. Orks (AdMech-Favored)
Auger Vision pings early Ork infantry mass near your natural by 0:50: early Beast Snaggas call for a 0:47 Emanatus Field Generator (garrison Rangers/Vanguards) plus 1:20 Sicarian Ruststalkers to body-block Squighog charges, transitioning into 4:08 Lv 5 Ironstriders (Autocannons vs. infantry/Deffkoptas; Lascannons vs. Gunwagons) and Kastelan Robots (keep Incendine Combustor flamers vs. Ork swarms). Equip Cognis Flamers on Kataphron Destroyers or Phosphor Blaster on Technoarcheologist vs. mass infantry; hold 5 CP Litany of the Electromancer (-50% global DR for 20s) for Mounted Guzcutta and Squighog dives, or drop 6 CP Rapid Fortification Assembly on raided flanks. Never stretch a single 50 R Cogitator Relay chain out to a forward Sensorium against Stormboyz or Deffkoptas—cluster 85 R Altars and 45 R Emanatus generators inside Forgeshrine radius 40 for redundant mesh protection.

Adeptus Mechanicus vs. Necrons (AdMech-Favored)
Auger silhouettes distinguish wide Warrior/Immortal bricks creeping forward from fast 3:40 Skorpekh staging at the Matrix edge. Against standard Necron macro, open Dual Altars + Ruststalkers (shreds early Scarabs and Warriors) or 0:00 Omnissian Cult Kataphron Destroyers (Plasma Culverins) → rush Lv 4 Corpuscarii Electro-Priests (~2:41, #1 counter to Necron bricks via AP 7 AoE + armour shred) → 4:00 Lv 5 Kastelan Maniple (+Datasmith Doctrina Wafer Exchange) → 5:22 Lv 7 Skorpius Disintegrator (Belleros artillery vs. static Warriors/Immortals; Ferrumite vs. Monolith/Doomstalker). Split-push outer Convergences and Crucibles with Vanguards/Ruststalkers, drop 9 CP Rad-Bombardment onto Resurrection Galleries + Citadel clusters to force Speed 2.3 Warriors off their Matrix, build a Void Shield Generator at Lv 9 to absorb Immortal/Deathmark fire, and always toggle Kastelans out of Protector Protocol the instant Necrons cast 9 CP Gravity Pulse.

Adeptus Mechanicus Mirror (AM vs. AM)
Start Scriptural Prognosis at 0:00 (+75% Auger Vision, 90s) to win first-shot intelligence and detect stealth Ruststalkers (backed by Technoarcheologist's Infoslave Skull if needed). Race Noosphere Lv 5 (22 NP) for discounted 278 R Ironstriders (~4:08) to snipe rival 4,500-HP Emanatus bunkers, mount Cognis Flamers on Kataphron Destroyers to burn enemy garrisons, then push Lv 7 (30 NP) for Skorpius Disintegrators (Belleros artillery vs. entrenched Skitarii/Kastelans; Ferrumite to win the tank duel). Sever your opponent's bridging Relays first to crash their Noosphere discount tier.

Competitive YouTube & Twitch Study Guide and Ladder Routine
Because KING Art Games is patching launch-week exploits and balance rapidly (with Hotfix 1.0.5 arriving 24 hours after global release), staying ahead of the meta means following active competitive creators on YouTube and Twitch rather than static pre-launch snapshots.

Content Creator (Platform)    Competitive Background & Focus    High-Value Content to Watch
Turin (@turinRTS) — YouTube & Twitch

Top 50 Diamond ranked PvP grinder; RTS tournament host

Live high-MMR 1v1/2v2 ladder VODs across all 4 factions, Stratagem timing showcases, orbital Drop Pod "Forbidden Tech," and patch-meta balance analysis

BlueInferno — YouTube

Exhaustive 1+ hour PvP unit & commander tier lists; ranked ladder grinding

All-faction unit/wargear grades, 12 Dawn of War 4 Noob Traps, Ork & Necron Chronomancer ranked ladder testing (cross-check pre-launch videos against Hotfix 1.0.5 changes)

uThermal (uThermal 2), VortiX (VortiX93), LucifroN (LucifroN7), Beastyqt — YouTube & Twitch

StarCraft II & Age of Empires IV pros climbing Top 10 DoW4 leaderboard

Crisp macro fundamentals, Adeptus Mechanicus ranked dominance (LucifroN7 13–0 climb, uThermal AdMech ladder VODs), and tight opener execution

Faraam (@Faraam1) — YouTube & Twitch

Former DoW2 Champion; #2 Space Marine ranked 1v1 climber

High-level Space Marine micro, defeating Top 10 Necron deathballs, and Necron/AdMech frontline 1v1 VODs

Enticity — YouTube & Twitch

Micro-focused RTS/Total War pro; "Noob to Pro" Rank 1 ladder series

Aggressive early cheeses ("6 Pool", "Dakka Maxing", "Unkillable Snail", Bunker counter-rushes) and micro-intensive trades

BikeRush (Bikerushownz), VulcanHDGaming, Hupsaiya, KroLuWar, Battlesey — YouTube & Twitch

Top 5 / Top 10 ranked grinders (C&C and RTS veterans)

Top-5 Necron & AdMech ranked matches, Chaplain-Outrider and Squighog rush guides, and anti-Ork meta counters

HelpingHans, Indrid Casts, Dawn Of War Central, WintergamingTV, Zerkovich, Yeertski — YouTube & Twitch

Veteran RTS educators, replay casters, and 40k balance commentators

First-5-minute openers for all 4 factions, Necron Sentry Pylon forward teleport tricks, economy ROI math, 1v1 replay casts, and patch-meta breakdowns

Four-Step Ranked Improvement Routine
Drill 5-Minute Openers in a Passive Sandbox: Start a 2-player Annihilation skirmish against a Necron AI with Necron Starting Dominion and Dominion Income set to None so the AI remains passive with only its starting squads; practice your 0:00–5:00 build order, free research queues, and hotkeys (Q attack-move, E halt, F1–F5 buildings, V attach, U wargear, X Reserves, and custom Stratagem Slot 5) until execution is automatic.

Focus-Fire Manually and Confirm Retreats Through Input Delay: Stop relying on the right-click-drag attack box in tight skirmishes—manually focus-fire one squad at a time to delete models and strip enemy DPS faster. Visually verify that every R retreat order registers before panning away (compensating for launch server-side selection lag), and cancel retreats once the icon turns yellow outside AoE range.

Scout Before Minute 2 and Match Wargear to Armour Breakpoints: Check every opponent's opening structure by 0:45–1:30 via Infiltrators, Gretchin, Scarabs, or Auger Vision, then inspect your U wargear panel before buying—pivoting to AP 6–8+ the moment Armour 6+ infantry or vehicles hit the field, and to flamers or rear flanks the moment Emanatus bunkers appear.

Filter Your Queue and Build a Backup HQ: Untick team queues when climbing pure 1v1 MMR (since all ranked formats share one Overall MMR ladder), and in Annihilation, construct a hidden second HQ structure against Necrons or hyper-mobile armies so a single late-game Translocation base race never steals a won match.
