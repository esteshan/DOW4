# Dawn of War IV: what we know about the game's internals

Everything here was read from the game's own code (dump.cs, the live reader, disassembly) unless a source is linked. Version observed: `7015.119086.2026-12-04` (`2026_11_delivery_day1`), Unity 6000.3.23f1. Update this file when something moves after a patch.

## Runtime basics
- IL2CPP, metadata v39. The `il2cpp_*` API is fully exported from GameAssembly.dll (about 240 functions). Object header 0x10, array header 0x20, array length at +0x18.
- Rendering is D3D11 on the `UnityGfxDeviceWorker` thread. The game's main thread is the IL2CPP VM thread; `LocalCommandHandler.Update` runs on it about 60 times a second.
- The battle tick advances about 19 per second.
- The game itself ships cimgui/ImGui.NET (its dev tools). `KingArt.Util.ImGUIColor` statics are uninitialised (all zero).

## Roots
- `KingArt.BattleLib.Battle.Instance` (static): every battle system. It changes per battle; re-read it each time.
  - `_currentTick`, `_commandHandler` (`LocalCommandHandler`, `RemoteCommandHandler` or `ReplayCommandHandler`), `_actions` (ActionLauncher), `_battleParticipantSystem`, `_resourceSystem`, `_unitSystem`, `_combatSystem`, `_veterancySystem`, `_upgradeSystem`, `_abilitySystem` (+0x1F8), `_statsSystem` (+0x150, ECS), `_retreatSystem`, `_manableStructureSystem` (+0x250), `_structureTransitSystem` (+0x240).
- `KingArt.GameCore.ServiceLocator.Instance`, `Assets.Code.Gameplay.CombatDirector.CombatDirector._instance`.

## Player
- `_battleParticipantSystem.<LocalOperator>` → `Operator` (`<PlayerName>`, `<AssignedSlot>` → `BattleSlot`: `<Id>`, `<Faction>`, `<TeamId>`, `<SubFactionId>` (null at match start in a 6P Ork skirmish, with `<AvailableSubFactions>` set, so most likely picked during the match; the pick itself not yet seen), `<SetArmyPainterSchemeId>`, `<IsRetreatDisabled>`, `_allowedAutoAbilities`).
- `<Operators>` Dictionary<int, Operator>: AI players are `AIOperator` with `AIOperatorConfig`; the human has `HumanOperatorConfig`.
- Selection: `Operator._selection` (`OperatorSelection`: `<MainSelection>`, `_selectedEntityIds` List<int>, `_selectedEntities`).
- Resources: `_resourceSystem._resources` Dictionary<BattleSlotId, BattleSlotResources> → `._resources` Dictionary<ResourceType, BattleSlotResource{Balance, Limit, Ignored}>. Limit −1 = uncapped.
  - **Population `Balance` is FREE capacity**, not used: two unit starts each lowered it by the unit's `PopulationCost`, and 200 − Σ live units' PopulationCost (~78) = Balance (122). So "122 / 200" means 78 used. Production pays population like any resource.
  - Income: `_resourceSystem._lastIncomePerSecond` Dictionary<BattleSlotResourceId{BattleSlotId, ResourceType}, LastIncomeData{UnmodifiedGross, Gross, Net}> per second, Net after tax and upkeep. Slot 1 read: req 19.3 unmodified / 24.4 gross / 12.4 net. Upkeep has its own `UpkeepIncomeModifier._lastUpkeepPerSecond`.

## Enums (values decoded from metadata)
- `Faction`: -1 Destructibles, 0 Neutral, 1 SpaceMarine, 2 Ork, 3 Necron, 4 AdeptusMechanicus, 5 ImperialGuard.
- `ResourceType`: 0 Requisition, 1 Power, 2 Population, 3 Waaagh, 4 ResearchPoints, 5 Dominion, 6 CommandPoints, 7 VictoryPoints.
- `AbilityType` (= ability subsystem key): 1 Buff, 2 MultiStep, 5 Aid, 6 Retreat (others exist).
- `AbilityState`: 0 ReadyToExecute, 1 Pending, 2 Executing, 3 Cooldown, 4 Paused. The game's `AbilityStateExtension.IsRunning` (RVA 0x33A4100) is true for 1, 2 and 4.
- `CombatState`: None, Standing, Moving, CombatDirector, Charging, Deployed.
- Enum literal values come from `il2cpp_field_static_get_value` (`enum CLASS`); never map by declaration order.

## Units
- `_unitSystem._units`: TypedIndexedPool<UnitId, Unit> (`_entries`, `_generations`, `_released`, `_activeList`). Live = own `<UnitId>` in `_activeList`. Id = index (low 23 bits) + generation << 23.
- `Unit`: `<EntityId>`, `<UnitId>`, `<DamageModelId>`, `<VeterancyId>`, `<BattleSlotId>`, `<Identifier>` (e.g. `unit_ork_boyz…`), `<Position>` (Vector2D X,Y), `_members` (List of Model), `_baseMemberCount` (NOT the squad maximum), `<SyncIsInReserve>`, `<AttachedToUnitId>`, `<AttachedUnitId>`.
- **Attached squads:** when a squad attaches to a hero (`abi_*_attach_character`), its models move into the hero's damage model. The squad then shows 0 members and `<AttachedToUnitId>` = the hero's UnitId. Its own models are still in `_unitSystem._models` with `Model.<OriginalUnitEntityId>` = the squad's entity id (alive = `<DeathTime>` == -1).
- **Bunkers:** `ManableStructureSystem._occupiedStructures` Dictionary<unitEntityId, ManableStructureId> (this is how the game's `IsInManableStructure` works) → `_structureStates` (ManableStructureState: MaxHealth, Armor, StructurePointsManned…). Structure entity id via `_structureEntityIdToStructureId`.

## Enemies, teams and relationships
- `_battleParticipantSystem.BattleSlots`: `BidirectionalList<BattleSlotId, BattleSlot>` (a List plus `_offset`; slot id = list index − `_offset`, offset 1 here, so slot −1 Destructibles is index 0). `BattleSlot.<RegisteredOperators>` List<Operator> (empty for slots without a player).
- `_relationships`: `Bidirectional2DArray<BattleSlotId, RelationshipFlags>` with `array` (RelationshipFlags[,]) at +0x10, `_xOffset` +0x18, `_yOffset` +0x1C. The getter (RVA 0x1BCF670) reads `array[(a + _xOffset) * len1 + (b + _yOffset)]`. The multi-dim array has its bounds pointer at +0x10 (`{length: usize, lower_bound: i32}` per dimension, 16 bytes each) and 4-byte elements from +0x20.
- `BattleParticipantSystem.IsEnemy(a, b)` (RVA 0x315FCF0) = `relationship[a, b] == 8` (EnemyFlags, exactly, not a bit test).
- `RelationshipFlags` literals: 1 MayNotAttack, 2 MaySeeEntityVision, 4 MayControlUnits, 8 MayConquer, 16 MayOnlyAttackExplicitly; combos AllyFlags 3, AllyFlagsConcealed 1, NeutralFlags 9, EnemyFlags 8, SelfFlags 7, Targetable 16, Attackable 24.
- Seen 2026-12-06 (6-slot networked Ork skirmish, ~20 min in): after our base was destroyed (stats `Lost` for our slot listed `bdg_ork_hq_s1`, production1-3, listening post, banners, cover, mekgun), `buildings` and `production` showed 0 for our slot while their map self-checks passed (115/115 structures, 11/11 producers), so 0 was correct. The `enemy` output there (`relationship[own,own] = 0`, "self-check FAILED … over 0 slots") was **not** caused by the elimination: the match ran on `RemoteCommandHandler`, so the snapshot was refused before any slot was walked and the fields kept their defaults. The text now prints "not run (refused)" in that case.
- Observed (Ork slot 1, a 5-slot mission): Destructibles 16, Neutral 9, self 7, AdeptusMechanicus AI 8 (enemy), a second Ork slot 1 (allied, concealed).

## Buildings (structures)
- `Battle._structureSystem` (`IStructureSystem`, live class `Assets.Code.Gameplay.Structures.StructureSystem`): `_entityIdToStructureId` Dictionary<int entityId, StructureId> and `_structureStates` SaveableDeferredReleaseIndexedPool<StructureId, StructureSimState>.
- The game's own walk (`StructureSystem.GetBattleSlotStructuresEntityIds`, RVA 0x7C7A70) iterates the dictionary and indexes `_structureStates._entries` with the **raw** StructureId (no 23-bit mask, no generation), then compares `state+0x44` (= `SharedState.BattleSlotId`) with the slot.
- `StructureSimState.SharedState` is an inline `StructureSharedState`: `EntityId`, `Identifier` (e.g. `bdg_ork_hq_s1`, `bdg_com_flagpole_s1`), `Position`, `BattleSlotId`, `DamageModelId`, `CurrentPhase`, `NecessaryPointsForNextPhase`, `RemainingPointsUntilNextPhase`, `IsProducing`, `IsResearching`, `IsUpgrading`, `LastProducedMemberIdentifier`.
- `StructurePhase`: 0 GhostPreview, 1 ConstructionMarker, 2 ConstructionSite, 3 FinishedStructure, 4 Conversion (literal values).
- Flag poles (`bdg_com_flagpole_*`) and power nodes (`bdg_*_powernode_*`) belong to the slot that holds them; their damage model is `Invulnerable` with health 0/1, so that is not damage.
- HQ `bdg_ork_hq_s1` read 8000/8000 and a listening post 3000/3000 (not compared with the HUD).

## Health and combat
- `_combatSystem._damageModels` (DeferredReleaseIndexedPool; `_isActiveEntries`). `DamageModel`: `DamageModelId`, `<SyncCurrentHealth>`, `<SyncMaxHealth>`, `<Armor>`, `Invulnerable`, `FirstMemberId` → `DamageModelMember.NextMemberId` chain (`IsAlive`, `<FullHealth>`), `_memberCount`, `_latestDamageTakenTick`.
- Live health is in the stats ECS: `DamageModel.get_CurrentHealth` / `DetermineHealthRatio` read the Health component through `DamageModel+0x50` (StatsHandle). The Sync fields mirror it and are live (they track damage).
- Open question: one squad's max read 12000 while its members' FullHealth summed to 6000. Not yet compared with the HUD.
- Weapons: `_combatSystem._weaponModels` (`_identifier`, `_sourceUnitEntityId`, `_damageModelId`, `IsMainWeapon`, ranges).

## Veterancy, upgrades, abilities
- Veterancy: `_veterancySystem._entityIdToVeterancyId[eid]` → `_models` → `VeterancyModel` (`CurrentLevel`, `AccumulatedExperience`, `EntityId`).
- Upgrades: `_upgradeSystem._entityIdToUpgrades[eid]` → `_entityUpgrades` → `EntityUpgrades.UpgradeSlots[]` (`<SlotTag>`, `_installedUpgradeIdentifier`, `SlotState`); in progress: `_entityIdToUpgradeProgressIds[eid]` → `_upgradeProgress` (`UpgradeProgressModel`).
- Abilities: `_abilitySystem._subSystems` ConcurrentDictionary<AbilityType, subsystem> → each subsystem's `_entityIdToAbilityIds` (MultiDictionary, keyed by unit entity id) → `_abilities` pool → `AbstractAbilityState` (`Identifier`, `_simulationData`, `State`, `Enabled`, `IsAutoExecuting`).
- Auto-cast capable = `_simulationData.AutoAbilityInfoIdentifier` non-empty. Retreat and heal are not auto-capable. Reinforce (`general_reinforce`) is, and spends resources.

## Wargear (upgrade slots)
- No data class is called wargear. "Wargear" is an input layer (`SelectedEntityContextMenuViewModel._inputWargearLayer`, `InGameChatViewModel._inputLayerInGameCommandsWargear`) for the upgrade-option overview. The data is the upgrade system.
- `_upgradeSystem._entityIdToUpgrades` has records for every slot's units and buildings. `EntityUpgradesId` uses the same index + generation << 23 encoding as units (e.g. 8388618 = 1<<23 | 10). `EntityUpgrades.<BattleSlotId>` gives the owner. Structures can have records too: in one match, 3 of 9 structure entity ids (615–617, most likely the Mechanicus AI's three turrets) were keys of `_entityIdToUpgrades`.
- `EntityUpgradeSlot`: `<Id>`, `<SlotTag>` (weapon, equipment, trait, attach, DefaultAbility, nob, moremodels, moremodels2…), `<SlotType>` (0 Single, 1 Double, 2 Loadout, 3 Immutable, 4 AttachBuff, 5 Managed), `SlotState` (0 Free, 1 Upgrading, 2 Installed), `SlottedUpgrade` (UpgradeOptionId, −1 when Free), `UpgradeOptions` List<UpgradeOptionId>, `_installedUpgradeIdentifier` (null when Free).
- Option names: `_upgradeOptions` Dictionary<BattleSlotId, pool<UpgradeOptionId, UpgradeOptionModel>>. Each model has `<ModelId>`, `<Identifier>` (`upg_…`), `<Status>` (0 Visible, 1 Hidden, 2 Locked), `<LockedReason>` (0 TemporarilyLocked, 1 UnavailableThisMission, 2 WeaponCrateLocked, 3 Crusades).
- Progress: `UpgradeProgressModel.IncreaseProductionProgress` (RVA 0x334DBA0) clamps `<Progress>` to [0, `<UpgradeTime>`], so the fraction done = Progress / UpgradeTime. `<UpgradeSlotId>` names the slot.

## Game-side errors seen in Player.log (not ours)
- `InvalidKeyException … No Location found for Key=Waaagh_Overcharge` from `VisualEffectSystem.HandleAddStatusEffectMessage` -> `ModelInstanceVfxController.OverrideMaterial`: a missing VFX material for an Ork status effect. Thousands per session, starting early in the session; it runs on the game's VFX update, not through our hook.
- `[ReactionSimState] Reaction of ork_gretchin_blasta has 0 flight length…` (a game data warning).

## Damage, armour and weapons (for smart wargear)
- Armour: `ArmorCalculation.CalculateDamageMultiplierFromArmor` (RVA 0x30D9790) = 1 − clamp(max(0, Armour − max(0, AP)) × `DamageReductionPerArmor`, 0, 1). Live `GameConfiguration._mainGameConfig` (static): `DamageReductionPerArmor` 0.08, `MinimumIncomingDamageRatio` 0.1, `InfantryMovingDamageModifier` 0.7, `ShootIntoMeleeFightMultiplier` 0.7, `MeleeSpecialistMeleeDamageTakenMultiplier` 0.7, `FallbackGarrison…DamageFraction` 0.5.
- Invulnerable save: `DamageModel.ApplyArmorAndInvulnerabilitySave` (RVA 0x3281B00) -> `ConsiderInvulnerabilitySave`: s = clamp(save) × (1 − clamp(invulnPen)). `DamageFlags`: 1 InvulnerabilitySaveAsDamageReduction (multiplier = min(armour, 1 − s)), 2 InvulnerabilitySaveAsDamageEvasionChance (hit blocked with probability s via `CombatSystem.GetRandom`), 4 AoEDirectHit, 8 AoESplashDamage, 16 NotShieldable.
- Armour class = `DamageModel.Tag` (`DamageModelTag`): 0 None, 1 LightInfantry, 2 Infantry, 3 HeavyInfantry, 4 LightVehicle, 5 Vehicle, 6 HeavyVehicle, 7 Monster, 8 Hero, 9 Structure. Live per unit: `DamageModel.<Armor>` (+0x40), `.Tag` (+0xB4), `<SyncInvulnerabilitySave>`. SM Intercessors / Assault Intercessors / Infiltrators and Guardsmen all read tag 2 Infantry (armour 1-4).
- Data registries: every `AbstractSimulationData<T>` has static `DataByName` (Dictionary<string, T>) on the inflated base class (reach it with `il2cpp_class_get_parent`). Seen: 427 UnitSimulationData, 89 VehicleSimulationData, 108 ModelSimulationData. Live `Unit._data` (+0xF8) is the UnitSimulationData (self-check: equals `DataByName[its Identifier]`).
- `UnitSimulationData`: `Models[]` (ModelDataAmount: `ModelDataIdentifier`, `BaseAmount`), `Vehicles[]` (VehicleDataAmount: `VehicleDataIdentifier`), `_armor`, `_invulnerabilitySave`, ranges. Model data: `WeaponSimulationDataDict`, `_maxHealth`. Vehicle weapons are `WeaponSimulationDataEx` entries in the vehicle data's `SystemData` list (Warboss: 5).
- `WeaponSimulationData` (`Enabled`, `SharedSimulationData`) -> `WeaponSharedSimulationData`: `_damage`, `DamagePerMinute`, `_cooldownDuration`, `_armorPenetration`, `_invulnerabilitySavePenetration`, `_maxRange`, `Type` (CombatInteractionType: 1 None, 2 Ranged, 4 Melee, 10 Special, 18 SecondaryRanged, 32 Charge, 66 AttachedCombiWeapon), `Extensions` (WeaponExtensionType flags), `AreaOfEffect` (own impact/blast damage, AP, efficiencies), `_areaBlastDamage`, `DamagePerSec`, `ProjectileIdentifier`, `_damageEfficiency` (List<float>, by tag). Damage lives in different extensions per weapon kind (SimpleDamage, area, projectile, duration/flamer): Kombi-Skorcha has 0 `_damage` + 350 blast and cooldown 0; Kombi-Rokkit 0 `_damage`.
- HUD damage ratings: `KingArt.Data.ModelData` / `VehicleData` (Unity-side `AbstractScriptableData<T>`, also with a static `DataByName`; 108 / 89 seen) have `UIBalancingData` {Light/HeavyInfantry, Vehicle, Structure} × {Min, Max}Damage. `KingArt.Data.UpgradeData` (488) has `VisualBalancingModifiers` (`UIBalancingModifierData`: per-class Min/Max deltas, `IsPercentage`) and `SimulationData` (the UpgradeSimulationData of the option). The HUD's upgrade tooltip `UpgradeItemViewModel.CalculateDamageDeltas` (RVA 0xB2D060) sums member ratings × count (`AddBalancingToDamageArrays`, RVA 0xB2FC30: indices 0 LI, 1 HI, 2 Vehicle, 3 Structure) and applies modifiers (`ApplyModifierToDamageArrays`). No game code maps `DamageModelTag` to these four classes for combat (`TryGetEntityRoleIcon` uses a data list).
- Commanders: `Battle._heroSystem` (`HeroSystem`, +0x200) `_heroUnits` pool of `HeroUnit` (`<Identifier>` = unit identifier, e.g. `unit_ork_warbossuniq_default`); members of a commander are `Vehicle` with `<IsHero>` true. A commander's armour tag can be HeavyInfantry (Warboss), not Hero.
- The game's own DPS: `Weapon.SimpleDamage.GetDpsPerInteraction(DamageModelTag)` (RVA 0x32AF1A0) works on a live weapon and reads the stats ECS (`Battle._statsSystem`). The HUD's upgrade preview `UpgradeItemViewModel.CalculateDamageDeltas` (RVA 0xB2D060) does not compute DPS; it sums designer ratings (`UIBalancingData`, see the HUD damage ratings note above). Smart wargear scores with those.
- Upgrade effect classes for weapon choices: `ConvertUnitActionConfigSimulationData` (`UnitIdentifier`, e.g. Gunwagon Killkannon/Zzap, Deff Dread variants), `ReplaceVehicleEnableDisableSubMeshesActionConfigSimulationData` (`VehicleIdentifier`, e.g. Warboss `ork_warbossuniq_shokkrifle` / `_megablasta` / `_twinbigshoota` / `_base`), `ReplaceModelInUnitActionConfigSimulationData` (`ReplacementModelIdentifier`, `AffectedModelIdentifiers`, e.g. Meganob Kombi-Skorcha / Kombi-Rokkit). Non-weapon: `AssignAbilityActionConfigSimulationData` (abilities, also the Warboss twin big shoota's attack), `CreateOwnedBuffActionSimulationData` (toughness), `EnableDisableSubMeshes…` (cosmetic), `ReplaceStructureActionConfigSimulationData` (buildings).
- The Warboss's weapon slot is a Loadout slot pre-installed with `weapon_default`; changing it is a replace, not a start. Requisition points (`bdg_com_requisition_s1`) list all four factions' listening posts as options.

## Research
- `Battle._researchSystem` (`KingArt.BattleLib.Research.ResearchSystem`): `_entityIdToResearchId` -> `_entityResearch` pool (`EntityResearch`: `<EntityId>`, `<BattleSlotId>`, `<ResearchOptions>` List of inline `EntityResearchOption{<Id>, <ConditionsModelId>}`); `_researchOptions` Dictionary<BattleSlotId, pool<ResearchOptionId, ResearchOptionModel>> (`<ModelId>`, `<Status>` 0 Visible/1 Hidden/2 Locked, `<Identifier>` `res_…`, `<Duration>` seconds, `_data` ResearchSimulationData: `Cost` ResourceCost[], `DependsOnResearch`); `_battleSlotResearch[slot].FinishedResearchIdentifiers`; `EntityIdToResearchProgressIds` -> `_researchProgress` (`<Identifier>`, `<Progress>`, `<ResearchTime>`, `<ResearchingEntityId>`); `_researchQueue` Dictionary<int,int>; const `RESEARCH_QUEUE_LIMIT`.
- Options are per slot, offered by several buildings (both production1 buildings list the same five). Ork research costs **Waaagh** (0, 28 or 40 seen), not requisition/power.
- The game has **no auto-research toggle** (`DropzoneDrop.<AutoQueueNextDrop>` is unrelated).
- Start path: `Battle.RequestStartResearch` -> `StartResearchCommand(BattleSlotId, ResearchOptionId, ResearcherEntityId)` -> `StartResearchCommandExecutor.Execute` (RVA 0x36979D0) copies them into `StartResearchAction` (ctor RVA 0x1188770) and `ActionLauncher.Add`. Not selection-scoped.
- `StartResearchAction.Execute` (RVA 0x3698970): `CanPayResources` -> `ResearchSystem.CanBeResearched` (RVA 0x3694A00: option on that entity, not Hidden/Locked, `CheckDependency`, not `IsResearched`, not `IsResearching` (slot-wide, by identifier), global + per-entity conditions) -> **`PayResource` before `StartResearch`**. `StartResearch` (RVA 0x3695030) has no soft refusal (its early exits are null-reference throws). `CanBeResearched` does **not** check the queue limit; only the HUD does.
- `HideDependencies(id)` (RVA 0x3696350) sets Hidden on options whose `DependsOnResearch == id` (cascade), not an exclusive choice.
- HUD item `ResearchItemViewModel` also has `_waaaghCostLock`, `_lockInScenario`, `_unavailableHere`, `_unavailableOtherBuilding` (not replicated).
- `StructureSharedState.IsResearching` stayed false while a building had a research progress entry (started through StartResearchAction); use the research system's own entries.

## Buying upgrades (what the game checks)
- HUD path: `Battle.RequestStartUpgrade` -> `StartUpgradeCommand(EntityId, BattleSlotId, UpgradeOptionId, UpgradeSlotId)` -> `StartUpgradeCommandExecutor.Execute` (RVA 0x3454E90) copies the 4 ints into `KingArt.BattleLib.Public.Upgrades.Actions.StartUpgradeAction` and calls `ActionLauncher.Add`. **Not selection-scoped.** The 4-arg ctor is RVA 0x115BE40.
- `StartUpgradeAction.Execute` (RVA 0x34B82A0): option Status Hidden or Locked -> stop; `GetUpgradeCost` (applies `SkirmishOverrides.Evaluate`) + `ResourceSystem.CanPayResources` -> stop if unaffordable; `UpgradeSystem.StartUpgrade`; pays (`PayResource`) **only if it started**.
- `UpgradeSystem.StartUpgrade` (RVA 0x3351B70): `ConditionSystem.IsConditionValid` on the option's condition -> logs and returns false if unmet. Then `EntityUpgrades.StartUpgrade` (RVA 0x34B5E70): slot must exist; option not already slotted/replaced anywhere in MultiSlotStartId..EndId; SlotType 3 Immutable / 4 AttachBuff refused; slot `IsRevertable`; `UpgradeOptionModel.IsExecutable`; slot Free and no related sub-entities; then sets SlottedUpgrade and SlotState = Upgrading. No Loadout-specific branch.
- HUD-only gate: `UpgradeModuleViewModel.Update` (RVA 0xB3CD50) sets `_isAbilityExecuting` = `AbilitySystemActor.IsUncancellableAbilityExecuting(eid, 2 MultiStep)` or `(eid, 3 TriggerWeapon)`; also a Last Stand mode. `AbilityType` literals: 0 None, 1 Buff, 2 MultiStep, 3 TriggerWeapon, 4 Charge, 5 Aid, 6 Retreat.
- Price: the nob (`upg_ork_boy_nob`) paid exactly its base `_data._upgradeCost` (req 10, power 5); read from the progress entry's `<PaidResources>` (ModifiedResourceCostSet._costs -> ReadWriteList.Writable List<ResourceCost>).
- When conditions fail the game writes `<Warning>: [StartUpgradeAction] Conditions failed for <upgrade> when upgrading entity #<eid>` to Player.log (`%USERPROFILE%\AppData\LocalLow\KingArt GmbH\DawnOfWar4\Player.log`). Seen for `moremodels` / `moremodels2` on new Choppa Boyz, Beast Snagga Boyz and Meganobz.
- Buildings use the same command: `StructureUpgradeSlotViewModel.Execute` (RVA 0x630290) calls `Game.StartUpgrade(entityId, slot, optionId, slotId)` (RVA 0x39564F0), which fills a `StartUpgradeCommand`.
- `UpgradeProgressModel.<UpgradeTime>` was 10 s for both burna and nob. Slot tags seen on Ork squads: weapon (Single), nob (Loadout), moremodels / moremodels2 (Single), equipment (Single or Loadout).

## Multiplayer model (from dump.cs class layout only, 2026-12-05; never observed live)
- Deterministic lockstep over a command stream: every client runs the full simulation and only player commands (`KingArt.CommandStream.Control.ICommand`) go over the wire. The type of `Battle._commandHandler` picks the source: `LocalCommandHandler` (`_commandBuffer`), `RemoteCommandHandler` (network command stream), `ReplayCommandHandler` (`_commandHistory` read from a stream, so a replay is just the recorded command list).
- Transport: `KingArt.Networking.Client` wraps `Lidgren.Network.NetClient` (UDP) to a `_host`/`_port` with a `_transferToken`; commands carry `_nextSeqID`. Server side exists as `GameSessionHost` / `ServerNetSessionDataControl` (a session host/relay, not a peer-to-peer mesh). Lobby/matchmaking backend is `KingArt.BasisServer` (SignalR/HTTP; `Player`, `Slot`, `ServerClaim`), Steam via `KingArt.PlatformToolkit.Steam`.
- Desync detection: clients declare state checksums (`Client._declaredStates`, `IClientStateChecksumProvider`, `Validation.Fletcher32Checksum`); the server's `SessionStateVerification` finds a consensus (`_consensusTick`, `_consensusChecksum`) and sends `AsyncServerErrorMessage` (`AsyncTick`, `EndTick`) to the odd one out.
- Lag handling: `RemoteCommandHandler._syncFsm` with states in-sync / recovery-chance / not-synced / waiting-for-speedup / disconnected; playback uses `AdaptiveVariableDelayPlaybackPolicy` (input delay `_targetDelay`/`_minDelay`, catch-up `_maxSpeedBonus`).
- `ActionLauncher.Add` changes simulation state outside the command stream. The automation hook resolves the current handler's own `Update(Single, Boolean)`; this path has not been verified in-game.
- Seen live (2026-12-06 ~02:46Z): a skirmish on `HiveCity_Manufactorum_HiveCity_01_Skirmish_6P_01` with `ScenarioType` 11 (Singleplayer + Multiplayer + Skirmish) ran on **`RemoteCommandHandler`**. Automation and the ENEMY snapshot reported a command-handler rejection. The reader log recorded zero sends for that battle.

## Scenario and mode
- `Battle._scenarioConfig` (+0xA0, `ScenarioConfig`): `<Identifier>` (e.g. `DesertWasteland_DesertIndustries_c02m01_TheSignal`), `<ScenarioType>` = `ScenarioModes` flags (1 Singleplayer, 2 Multiplayer, 4 Campaign, 8 Skirmish, 16 Crusade, 32 TheLastStand), `MissionType` (0 Annihilation, 1 Domination, 2 Dropzone, 3 Conquer, 4 Protect, 5 Assault, 6 Race, 7 GatherAndKill, 8 Pathway, 9 TheLastStand), `<SelectedGameMode>`.
- `Battle._gameMode` `GameMode` (0 Default, 1 Dropzone, 2 Domination, 4 TheLastStand).
- In the AdM campaign mission c02m01 (modes 5 = Singleplayer + Campaign, Pathway) the player had **no production buildings** and **no income**: `_lastIncomePerSecond` gross/net 0 for every resource, requisition flat at 591. Income-based rules must treat "no gross income" as "no economy".

- Production can be switched off per slot by a scenario: `BattleSlot.<IsProductionDisabled>` (+0x30, BattleSlot of `_battleParticipantSystem.BattleSlots`). `BattleSlotConfig.<DisableProduction>` is the config side, and the HUD mirrors it in `SelectedEntityContextMenuViewModel._productionDisabledByScenarioConfig` → `ProductionModuleViewModel.UpdateInfo(productionDisabledByScenarioConfig, …)`. Not yet read live.

## Positions
- Units: `Unit.<Position>` (Vector2D). Structures: `StructureSharedState.Position`. Both are world units; the maps seen span about −700..700 (c02m03: x −98..491, y −378..213 for everything visible).
- Recently hit = `DamageModel._latestDamageTakenTick` within 95 ticks (5 s). The battle tick runs at about 19 per second.

## Statistics and match outcome
- `Battle._statisticSystem` (+0x158, `StatisticSystem`). Its dictionaries are `ReadWriteDictionary` → `Writable` Dictionary. The key types are generic `ValueTuple`s whose field Kind is Unknown: resolve the layout with `field_get_type` + `class_from_type` (`stats.rs`).
  - `_stringStatisticData` (StatisticType, BattleSlotId, string identifier) → float: only **Produced (0) and Lost (1)**, per unit or building identifier, for **every** slot, including vehicle sub-identifiers (`vehicle_ork_squighogboy_standard`) and structures.
  - `_statisticData` (StatisticType, slot, int) → float: per-slot totals.
    - Produced key 0 (62 for us);
    - ResSpent key = ResourceType (0 req 28784, 1 power 3047, 2 pop 130);
    - DamageDealt key 0 (817k);
    - ResEarn per resource.
  - `_unitsKilledByType` (base identifier → kills, not split by killer).
  - `_armyRatingChangeGraphValue` slot → List<(int tick, float rating)>; e.g. us 363, the Mechanicus AI 453.
- StatisticType literals: 0 EntityProduced, 1 EntityLost, 2 EntityKilled, 3 ResourceEarn, 4 ResourceSpent, 5 DamageDealt, 6 ResearchCompleted, 7 StructuresDestroyed.
- `Battle._outcomeSystem` (+0x90): `_systemState` (1 Evaluating, 2 EvaluationDisabled, 3 GameFinished), `_finishedResult` (0 MatchVictory, 1 TeamLost, 2 Draw). The result reads **0 MatchVictory while still Evaluating**, so trust it only at state 3. Also `_finishedTypeOnWin` (0 None, 1 OutcomeFulfilled, 2 PlayerQuit, 3 PlayerDisconnected, 4 PlayerSurrendered) and `_winningTeams` / `_losingTeams` List<TeamId>.
- Verified at a real win: state 3, result 0, `_finishedTypeOnWin` 1 OutcomeFulfilled, `_winningTeams` [1] (ours), `_losingTeams` [2]. A third-team AI (team 3) was in neither list. The battle stayed readable for minutes after the finish (the end screen), so polling every 2 s catches it.
- `IdentifierKilledByIdentifierTracker` is a one-pair achievement tracker, not a kill matrix.

## Adeptus Mechanicus (verified in campaign missions, 2026-12-06)
- **Building identifiers** follow the same patterns as Ork, so priority classification works unchanged:
  - `bdg_adm_listeningpost_s1` → `upg_adm_listeningpost_upgrade1` (150 req, 20 power) → `_s2` → `upgrade2` (150, 30);
  - `bdg_adm_powernode_corner_s1` with `upg_adm_powergenerator1..3` (150 req);
  - `bdg_adm_hq_s1`, `bdg_adm_production1_s1`.
- **Units seen:**
  - HQ: Datasmith (90 req; cheapest paid 85.5), Skitarii Marshal (370/30, LIMITED), Technoarcheologist (hidden, LIMITED), Knight Castellan (1000/380, locked);
  - production1: Skitarii Rangers (100; paid 85), Vanguard (100), Sicarian Ruststalkers (240/18), Ironstrider (370/30).
- **Research:** AdM research costs nothing (empty cost); the HQs list datasmith_free_1..3, noovision_range, fortification_price_reduction, upkeep_decrease, selfrepair_basebuilding.
- **Upgrade conditions:** `EntityUpgrades.UpgradeOptionIdToConditionId` (Dictionary<UpgradeOptionId, ConditionsModelId>) and `Battle._conditionSystem` (+0x148) `._activeConditions` pool of `ConditionsModel` {ModelId, EntityId, IsValid, Conditions[]}. `UpgradeSystem.StartUpgrade` (RVA 0x3351B70) calls `ConditionSystem.IsConditionValid` on that id. AdM `upg_adm_sicarian_moremodels(2)` read IsValid = false while the game logged `Conditions failed`.
- Auto-cast: 34 of 96 AdM abilities are auto-capable, all switched on.

## Resource points
- A requisition point `bdg_com_requisition_s1` has one Single slot `listeningpost` offering all four factions' posts, all Visible to an Ork player:
  - `upg_spm_listeningpost` (50 req, 15 power), `upg_ork_listeningpost` (100/10), `upg_adm_listeningpost` (150/10), `upg_nec_listeningpost` (10 Dominion).
  - Each option's effect is a `ReplaceStructureActionConfigSimulationData` (`ReplaceStructureSimulationDatas[{StructureIdentifier, Faction}]`) building `bdg_<fac>_listeningpost_s1`.
- Built posts (StructureSimulationData via DataByName, 132 entries):
  - every one has `ResourceProducerSimulationData` req `_amount` 2.1667 (per second, about 130/min) plus dominion 0.1;
  - Ork 3000 HP, armour 2, two `WeaponSimulationDataEx` (it shoots);
  - Space Marine and Necron 2000 HP, armour 4;
  - Mechanicus 2100 HP, armour 6, plus research 0.0055 and Noosphere providers.
- Ork posts are upgraded by `upg_ork_listeningpost_upgrade1` (#149, 200 req, 10 power, 10 Waaagh) and `_upgrade2` (#150) on slot `listeningpost`.
- Power nodes `bdg_ork_powernode_{edge,open}_s1` have slots `upg_powergenerator1..3` (#156–158, 150 req each). These are not structure replacements.

## Unit production
- `Battle._productionSystem` (+0xD0, `ProductionSystem`): `_entityIdToProducerId` Dictionary<int, ProductionProviderId> -> `_producers` (DeferredReleaseIndexedPool; `Producer`: `_entityId`, `_battleSlotId`, `_productionSlots`, `_availableProductionSlots`); `_productionOptions` TypedIndexedPool<ProductionOptionId, ProductionOptionModel> (no own-id field: ids from `_activeList`, index = low 23 bits, generation checked); `_productionProgress` TypedIndexedPool of `ProductionProgressModel`; `_productionQueue` Dictionary<ProviderId, int>.
- `ProductionOptionModel`: `<ProductionProviderId>`, `<Status>` (0 Visible, 1 Hidden, 2 Locked), `<LockedReason>`, `<Identifier>` (the unit identifier), `<IsLimitedUnit>` (commanders), `<SpawnsBuildingInsteadOfUnit>`, `<BuildCosts>` List<ResourceCost> (base), `<PopulationCost>`. Our self-check: a progress entry's option `Identifier` == its `<UnitIdentifier>` (3/3).
- `ProductionProgressModel`: `<ProductionOptionId>`, `<ProducerEntityId>`, `<BattleSlotId>`, `PaidResources` (ModifiedResourceCostSet -> `_costs.Writable` List<ResourceCost>), `<UnitIdentifier>`, `<MatureProductionTime>` (240 for Boyz), `<ProductionTimeMultiplier>` (0.5 seen), `<ProductionProgress>` (ticks).
- Observed Ork options (one HQ, three production buildings): HQ = Warboss/Bigboss/Wurrboy commanders (LIMITED), Gretchin, Choppa/Shoota Boyz, Gorkanaut; production1 = Boyz, Stormboyz, Flash Gitz, Meganobz; production2 = Bomb Squig, Beast Snaggas, Squighogs, Wurrboy base; production3 = Mekboy, Deffkopta, Deff Dread, Gunwagon. Ork units list a **Waaagh** cost (10–70) besides req/power; population costs 1–13.
- **Price:** a Choppa Boyz start (base 160 req) recorded `PaidResources` req 0, power 0, pop 1 in this match. `ProductionSystem._cheapestCostCache` (Dictionary<BattleSlotId, Dictionary<string, ModifiedResourceCostSet>>, filled by `OnUnitProducedWithCosts`) keeps the cheapest price paid per unit identifier (also `*_base` variants). Slot 1 read:
  - Boyz req 0;
  - Beast Snaggas 112.5/11.2, Squighogs, Flash Gitz 187.5/18.8, Mekboy 75/7.5 (all −25%);
  - Deff Dread, Gunwagon, Stormboyz, Gretchin at base. Execute multiplies `BuildCosts` by a producer/stat multiplier (a virtual call, likely `Producer.BuildCostMultiplier`, RVA 0x32128B0, stats ECS); which modifier made it 0 is not traced.
- Start path: `StartProductionCommand(BattleSlotId, ProductionOptionId, EntityId)` -> `StartProductionCommandExecutor.Execute` (RVA 0x319FFE0) builds `StartProductionAction` with the three ints and `_payResourceCost` = 1 (the 4-arg ctor, RVA 0x2ACBE10, stores +0x10 slot, +0x14 option, +0x18 entity, +0x1C bool) and calls `ActionLauncher.Add`. **Not selection-scoped.**
- `StartProductionAction.Execute` (RVA 0x3204230): option active (TryGetActive) and `Status == 0` Visible, else stop. It then builds the cost set: BuildCosts × multiplier, plus type 2 Population = `PopulationCost`. If paying: `CanPayResources` (refuse -> a warning in Player.log) -> `PayResource` -> `StartProduction` (inflated, RVA 0x1CA7DF0). StartProduction re-checks active + Visible (same as Execute, same call) and creates the progress entry. `ProductionSystem.StartProductionInternal` (RVA 0x32193D0) only exits through null/index exceptions. So a start that passes Execute's checks can't lose its payment.
- HUD-only gates (not copied): `ProductionModuleViewModel` `MaxQueuedProductionClicks`, `CanCurrentlyStartProductionFromCurrentButtonState` (button-state flags), `_allowProduction` / `UpdateInfo(productionDisabledByScenarioConfig)`.
- **Designer role tags:** `UnitSimulationData._typedTags` (List<`Rotorz…TypeReference`>, `classRef` string) carries `Tag+Role_AntiInfantry` / `Role_AntiVehicle` / `Role_AllRounder`, `Tag+Type_*` (Infantry, HeavyInfantry, Vehicle, Walker, Monster, Hero, Bike, Cavalry, Flying), `Phase_*`, `Set_*`, `Attach_*`. Gretchin have no Role tag. Every Ork infantry squad has `ConstructorSimulationData` and the same 10 `StructureBuildOptionSimulationData` entries, so those don't mark builders.
- Unit data also has `IsHeroUnit`, `_requisitionUpkeep` / `_powerUpkeep` (Boyz 28 req/min, Gretchin 2, Gorkanaut 120). The unit's armour class is the `Tag` of its `CombatSimulationData` entry in `SystemData` (== live `DamageModel.Tag` for 23/23 of our units).

## Writing to the game (what works)
- `ToggleAutoAbilityCommand` → executor → `ToggleAbilitiesAutoExecuteAction(_entityIds = current UI selection)`. Selection-scoped, so don't use the command. We build `ToggleAbilitiesAutoExecuteAction(List<int>{eid}, toggle=true, type, identifier, eid, false)` and call `Battle._actions.Add(action)`. `_toggle` sets rather than flips; `useModifier` = saveForFutureAbilities.
- `UseAbilityCommand` → `UseAbilityAction` (selection-scoped). The single-unit constructor `UseAbilityAction(int eid, AbilityType, string identifier, int target, Vector2D, Vector2D)` makes its own list; `Execute` sends type 6 to `StartRetreatAbility`; target −1 = the game picks the retreat point.
- `ActionLauncher.Add` queues; the action runs in the simulation's next action phase.
- `RetreatSystem._retreatingEntities` did NOT contain a squad that was verifiably retreating. Use the retreat ability's `State` with IsRunning instead.

## Selection, command frames and tick order (static reading plus read-only live memory, 2026-12-06Z; nothing sent)
Read with `dow4-disasm`. The `ComputeTick` type order was resolved read-only from the running game (ReadProcessMemory on each `PerformAll<T>` thunk's MethodInfo → rgctx[0] Il2CppType, matched against the `byval_arg` of the dump.cs klass addresses).

**Selection is simulation state, changed only by an action.**
- `OperatorSelection` (`Operator._selection`, +0x28) has these fields:
  - `<MainSelection>` (+0x10);
  - `_selectedEntities` (Dictionary<int,int>, +0x18);
  - `_selectedEntityIds` (List<int>, +0x20);
  - `_hoveredUnits`.
- `SelectCommand(SelectMode, List<int> entityIds, BattleSlotId)` has `SelectMode` values 0 AddEntities, 1 RemoveEntity, 2 Clear, 3 SetMainSelection.
- `SelectCommandExecutor.Execute` (RVA 0x319FA80) does **not** write the selection. It allocates a `SelectAction` {`_operatorId` = the command's `_operatorId`, mode, `_entityIds` = the command's list (the same reference, not copied), `_battleSlotId`} and calls `ActionLauncher.Add`.
- `SelectAction.Execute` (RVA 0x31D5040) calls `GetOperator(_operatorId)` and then, by mode:
  - 0: `OperatorSelection.AddEntity` for each id. It does not clear first. AddEntity (RVA 0x36A9B20) skips duplicates and checks the unit system, including `IsUnitAttachedToAnotherUnit` (only partly read);
  - 1: removes each id from the dictionary and the list;
  - 2: `Clear` (RVA 0x36A9DA0) empties the dictionary and the list but **does not reset `MainSelection`**;
  - 3: `MainSelection` = the **last** id of the list, or −1 if the list is empty.
  - Then it posts a `SelectionChangeMessage(slot, …)` to `Battle+0x30`. The `BattleSlotId` only goes into that UI message and is not stored in the selection.
- The UI's `KingArt.Selection.SelectionManager` (`SelectHovered`, `SelectAll`, `SelectAllOfIdentifier`) sends **two** commands per selection: `Battle.RequestSelect(Clear, list, slot)` and then `RequestSelect(AddEntities, list, slot)`. `Game.Select` uses the same path. `Battle.RequestSelect` (RVA 0x30B6C60) builds the `SelectCommand` and passes it to `_commandHandler` through a virtual call.
- Other writers of the selection are all simulation-side:
  - `BattleParticipantSystem.ReplaceSelection` (RVA 0x315F290);
  - `Operator.ExecuteReplaceSelection` (RVA 0x36A9700);
  - `OperatorSelection.ReplaceEntity`.
  - A call-site scan found no other caller of AddEntity, RemoveEntity, Clear or ReplaceEntity. `set_MainSelection` shares its RVA with other trivial setters, so its callers were **not** scanned (unverified).
- **Exact restore** of the simulation selection takes three commands: `Clear`, then `AddEntities(original list, in order)`, then `SetMainSelection([original main])` (or `[]` for −1).
  - The battle slot needs no restoring. Send the local operator's `AssignedSlot`, as the UI does.
  - Caveat: AddEntity applies its filters again, so a unit that died or got attached in between drops out.
  - The codebase has no save/restore path; it only reads `_selectedEntityIds` to refuse tests on selected units.

**Frames: the tick is the last command of each frame.**
- `LocalCommandHandler.Request` stores the command in `_commandBuffer` (`CommandBuffer._commands`, a FIFO Queue). `LocalCommandHandler.Update` calls `PlaybackBuffer.UpdateLocal` → `RequestFrame` (RVA 0x3790D20).
- `RequestFrame` builds `Frame(tick)`, drains **every** queued command into `Frame.Commands` in order, then **appends a `TickCommand` last**.
- `NextFrame` calls `PrepareFrame`, then `ProcessCommand` for each command in order, then `ConcludeFrame`. Resolved: the interface class at all three call sites reads live as `ICommandReceiver`, and slots 3, 5 and 4 are `PrepareFrame`, `ProcessCommand` and `ConcludeFrame` in its declaration order.
- **While the game is paused, commands are dropped, not queued.** `LocalCommandHandler.Request` (RVA 0x395E930) asks `ITimeScaleManager.get_IsPaused`. If paused, it drops the command unless `ICommand.get_StillStoreWhenPause` is true; only `TriggerMovieFinishedCommand`, `TriggerNotificationReceivedCommand` and `SkipMissionCommand` return true. Otherwise it calls `AssignOperatorId(_commandBuffer._operatorId)` and `AssignRequestId(_nextRequestId++)` and enqueues. So a select, use-ability or restore requested while paused is lost: re-read the selection to confirm a restore, and retry it.
- `Battle.ProcessCommand` (RVA 0x30B97A0) looks up the executor by command type and runs it **synchronously**. When a `MainGameConfig` flag is set, it also records the command into the command history (that is the replay).
- `TickCommandExecutor.Execute` (RVA 0x31A00D0) is the only caller of `Battle.ExecuteTick` (RVA 0x30B99F0), which calls `ComputeTick` (RVA 0x30B9BF0). So every executor of a frame runs **before** that frame's tick.
- Not checked: whether `UpdateLocal` can emit more than one frame per `Update` (catch-up). It doesn't change the order above.

**Tick: actions run grouped by type, in a fixed order.**
- `ActionLauncher.Add` (RVA 0x31991F0) puts each action into a per-Type `ActionQueue` (FIFO within the type).
- `ComputeTick` first calls `ActionLauncher.Process` (delayed actions), then `PerformAll<T>()` for about 200 action types in a fixed order. The ones that matter here:
  - #1 RemovePlayerFromBattleAction;
  - **#2 SelectAction**;
  - #26 StartResearchAction;
  - #29 StartProductionAction;
  - #33 StartUpgradeAction;
  - **#57 UseAbilityAction**;
  - … **ToggleAbilitiesAutoExecuteAction** at call site RVA 0x30BBBF2 (about #160).
- dump.cs lists no other method starting between `ComputeTick` (RVA 0x30B9BF0) and RVA 0x30BBC00, so call site 0x30BBBF2 is inside `ComputeTick`.
- So actions run in **type order, not submission order**. A selection change made in a frame is applied before any UseAbility or Toggle action of the same tick runs.

**The two selection-scoped commands.**
- `ToggleAutoAbilityCommand` {`_toggle`, `_type`, `_identifier`, `_ownerEntityId`, `_useModifier`}. Its executor (RVA 0x31A0120) builds `ToggleAbilitiesAutoExecuteAction` with:
  - `_multiTargeting` = 1;
  - `_entityIds` = `operator._selection._selectedEntityIds`, the **live list reference, not a copy**;
  - the other fields copied from the command.
  - `Execute` (RVA 0x3208EB0) returns at once if `_entityIds.Count` ≤ 0. In multi-target mode it resolves the ability from (`_ownerEntityId`, `_identifier`, `_abilityType`) through `Battle+0x1F8` (AbilitySystem), checks `TryGetBattleSlotId(owner)`, and then **enumerates `_entityIds` at Execute time**. So it uses whatever the live selection holds during the tick.
  - Not read: the per-entity filter inside that loop (probably "has this ability").
- `UseAbilityCommand` {`TargetEntityId`, `_type`, `_id`, `_identifier`, target position and direction, `_useModifier`, `_isQueuedOrder`}. Its executor (RVA 0x31A0A10) passes the live selection list and `MainSelection` to `UseAbilityAction`'s 12-argument ctor (RVA 0x320CED0). The ctor and `Init` (RVA 0x320D0A0) allocate a fresh list and **copy** the ids into it, so the caster set is fixed when the executor runs.
  - `Execute` (RVA 0x320D900), `StartAbility` (RVA 0x320D9A0) and `StartRetreatAbility` (RVA 0x320E490) never call `GetOperator` and never touch `OperatorSelection` anywhere in RVA 0x320D900–0x320F110. They read only the action's own `_entityIds` (+0x18) and `_mainSelectionEntityId` (+0x4C).
  - Their callees (`OrderSystem.AddUseAbilityOrder`, `BehaviourSystem.OrderUseAbility`) were not traced.
- Callee at RVA 0x2545FA0 (called from the ctor and `Init`): **`List<T>.InsertRange(int index, IEnumerable<T> collection)`**.
  - Resolved live: the MethodInfo passed in r9 reads as `System.Collections.Generic.List`1::InsertRange`, argc 2, method pointer RVA 0x2545FA0. It comes from the rgctx of the global MethodInfo `List`1::AddRange` (method pointer RVA 0x25456B0, global at RVA 0x88118A0).
  - The body agrees:
  - it throws ArgumentNull on a null collection, and ArgumentOutOfRange if index > `_size`;
  - for an `ICollection<T>` it copies in bulk; otherwise it enumerates and calls `Insert(index++, x)` (RVA 0xCA3AB0);
  - it is called with index = `_size` of the list that was just cleared, so it is an inlined `AddRange`.

**Consequences for driving these commands through the stream.**
- **Retreat equivalence is unverified.** Not read: which `RequestUseAbility` overload the HUD's retreat button sends (`Game.UseAbility(type, target, pos, dir, useModifier, isQueued)` exists and has no identifier), and whether the executor's action (`forceRetreat` 0, `useCustomRetreatPosition` 0, id or identifier as sent) behaves like the 6-argument direct constructor we use today.
- UseAbility (e.g. retreat) needs two frames:
  - frame N: `[Clear, Add(unit), SetMain(unit)]`;
  - after `_currentTick` advances, check that the live selection is exactly `[unit]` and main is `unit`;
  - frame N+1: `[UseAbility, Clear, Add(original), SetMain(original)]`.
  - The executor copies `{unit}` before the restore's SelectActions run in that tick. The check just before sending is exact **for the caster set**, because the live selection only changes inside `ComputeTick`, which runs after every command of the frame (assuming no off-tick writer; see the `set_MainSelection` caveat above). It does **not** protect the restore; see the race below.
- Toggle also needs two frames:
  - frame N: `[Clear, Add(unit), SetMain(unit), ToggleAutoAbility(owner = unit)]`. SelectAction (#2) applies `{unit}` before Toggle (about #160) enumerates the live list in the same tick;
  - restore no earlier than frame N+1. A restore in frame N would run its SelectAction before the Toggle, and the Toggle would then act on the restored selection.
- **Selection race (accepted side effect, don't rediscover it):** a player click that lands in the queue after our commands (UI updates and our `LocalCommandHandler.Update` hook share the main thread, so order within a Unity frame is not fixed):
  - The check before sending is **not** enough on its own. A click that is queued in `CommandBuffer._commands` but not yet applied passes the live-selection check. Our restore then runs after it in the same `PerformAll<SelectAction>` and overwrites the newer selection. The saved "original" can be stale in the same way.
  - A correct restore checks and sends in the same hook call, and also looks at the pending queue (`CommandBuffer.PeekReceived`) for local `SelectCommand`s.
  - Any other selection-scoped order the player gives in that window (move, attack, an ability button) lands on the temporarily selected unit.
  - UseAbility: if the live selection or the pending queue shows a player change, don't send and don't restore. The player's new selection is their intent.
  - Toggle: it can't be caught. The player's SelectAction runs after ours in the same `PerformAll<SelectAction>`, so the Toggle switches that auto-ability on for every selected unit that has it. `_toggle` sets rather than flips, so the damage is limited to extra auto-cast being switched on.
  - In both cases the visible selection jumps for one or two ticks (about 50–100 ms) and a `SelectionChangeMessage` is posted twice.
- **Replay cost:** each automated action becomes 7 recorded commands (3 select, the action, 3 restore). The direct `ActionLauncher.Add` path records **nothing**, so a replay of a match where automation acted can't reproduce those actions.

## Collections in this runtime
- Dictionary (.NET Core layout): `_entries` Entry{hashCode, next, key, value}; free slot = next < -1 (or hashCode < 0); live count = `_count - _freeCount`.
- HashSet (Mono layout here): `_slots` Slot{hashCode, next, value}, `_lastIndex`, `_freeList`; free = hashCode < 0.
- ConcurrentDictionary: `_tables._buckets` Node[] with `_key`, `_value`, `_next`.
- `il2cpp_class_array_element_size` takes the ELEMENT class.
- KingArt pools: `TypedIndexedPool` (`_entries`, `_generations`, `_activeList`); `DeferredReleaseIndexedPool` (`_entries`, `_isActiveEntries`). `MultiDictionary` = `_dictionary[key]` → id → `_listBucket` pool → `ReadWriteList.Writable`.

## Known issues fixed
- hudhook 0.9.3 called `VSGetConstantBuffers(0, 16, …)`, but D3D11 has 14 slots. That read past d3d11's table and crashed during a battle teardown (access violation on UnityGfxDeviceWorker). Fixed in `vendor/hudhook`.

## Reader change (2026-12-05)

At the user's request, feature checks on Battle._commandHandler and the human-operator count were removed, along with the corresponding statistics filter. This changes reader behavior only; it establishes no new fact about the game's command dispatch. The hook now resolves the live handler class and verifies its Update RVA. No new live behavior was tested.

## Error-report declarations for manual handoff (2026-12-05)

`AsyncServerErrorMessage` declares Token, EndTick and AsyncTick (runtime/dump.cs:571456-571464). `BugReportService.CreateDebugSnapshotForAsync` takes asyncPath, replayPath and performancePath and declares helpers for screenshot, log, save, async dump, battle plan and metadata (runtime/dump.cs:642340-642359). `SnapshotItem` declares session/scenario/slot/mission/faction metadata (642385-642418). These are declarations only; the exact report payload and UI wording have not been inspected or verified.
