//! Smart wargear scoring (worker thread, read-only).
//!
//! Every simulation-data type has a static registry `AbstractSimulationData<T>.DataByName`
//! (Dictionary<string, T>); we reach the inflated base class with il2cpp_class_get_parent on
//! UnitSimulationData / VehicleSimulationData / ModelSimulationData.
//!
//! An upgrade option's `_data.UpgradeEffects` decide what it does to the unit's weapons:
//!   ConvertUnitActionConfigSimulationData.UnitIdentifier          -> a whole new unit loadout
//!   ReplaceVehicleEnableDisableSubMeshes….VehicleIdentifier       -> a whole new vehicle loadout
//!   ReplaceModelInUnitActionConfigSimulationData.ReplacementModelIdentifier
//!     (+ AffectedModelIdentifiers)                                -> one model swapped
//!   EnableDisableSubMeshes                                        -> cosmetic, ignored
//!   anything else (AssignAbility, CreateOwnedBuff, …)             -> not scorable as damage
//! Weapons: model data `WeaponSimulationDataDict` and every data's `SystemData` entries of class
//! WeaponSimulationData (only `Enabled` ones) -> `SharedSimulationData` (WeaponSharedSimulationData):
//! `_damage`, `DamagePerMinute`, `_cooldownDuration`, `_areaBlastDamage`, `_armorPenetration`,
//! `_invulnerabilitySavePenetration`, `_maxRange`, `Type` (CombatInteractionType: 4 Melee,
//! 32 Charge = melee; 2 Ranged, 18 SecondaryRanged, 66 AttachedCombiWeapon = ranged),
//! `_damageEfficiency` (List<float> indexed by DamageModelTag).
//!
//! Damage model (from the game's code):
//!   armour   ArmorCalculation.CalculateDamageMultiplierFromArmor (RVA 0x30D9790):
//!            1 - clamp(max(0, Armour - max(0, AP)) * DamageReductionPerArmor, 0, 1),
//!            floored at GameConfiguration.MinimumIncomingDamageRatio
//!   invuln   DamageModel.ConsiderInvulnerabilitySave: s = clamp(save) * (1 - clamp(invulnPen));
//!            evasion-chance hits are blocked with probability s (expected (1-s)*armour), the
//!            damage-reduction form uses min(armour, 1-s). We score with the evasion form
//!            (the lower of the two).
//! Values are base data (`_` fields); skirmish overrides and research buffs are not applied.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::dossier::{Ctx, battle_root};
use crate::index::static_base;
use crate::il2cpp::P;
use crate::player::{class_full, dict_entries};
use crate::shared::Shared;
use crate::units::list_items;
use crate::mem;

#[derive(Clone, Debug, Default)]
pub struct Weapon {
    pub name: String,
    pub damage: f32,
    pub blast: f32,
    pub cooldown: f32,
    pub per_minute: bool,
    pub dps: f32,
    pub ap: f32,
    pub inv_pen: f32,
    pub range: f32,
    pub melee: bool,
    pub kind: i64,
    /// Diagnostics: WeaponExtensionType flags, DamagePerSec, ProjectileIdentifier, AreaOfEffect present.
    pub extensions: i64,
    pub dps_field: f32,
    pub projectile: String,
    pub area: bool,
    /// Efficiency per DamageModelTag index (1.0 when the list is shorter).
    pub eff: Vec<f32>,
}

impl Weapon {
    fn eff(&self, tag: i64) -> f32 {
        usize::try_from(tag).ok().and_then(|t| self.eff.get(t).copied()).filter(|v| v.is_finite()).unwrap_or(1.0)
    }
}

/// A set of weapons with model counts.
pub type Loadout = Vec<(Weapon, f32)>;

#[derive(Clone, Debug)]
pub enum OptionEffect {
    /// Replaces the whole loadout (ConvertUnit / ReplaceVehicle).
    Full(Loadout),
    /// Swaps one model: weapons gained, weapons lost (affected = AffectedModelIdentifiers).
    ModelSwap { add: Loadout, remove: Loadout, affected: Vec<String> },
}

#[derive(Clone, Debug, Default)]
pub struct Target {
    pub name: String,
    pub hp: f32,
    pub armor: f32,
    pub tag: i64,
    pub invuln: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Rules {
    pub per_armor: f32,
    pub min_ratio: f32,
}

impl Default for Rules {
    fn default() -> Self {
        Rules { per_armor: 0.08, min_ratio: 0.1 }
    }
}

pub fn tag_name(t: i64) -> &'static str {
    match t {
        1 => "LightInfantry",
        2 => "Infantry",
        3 => "HeavyInfantry",
        4 => "LightVehicle",
        5 => "Vehicle",
        6 => "HeavyVehicle",
        7 => "Monster",
        8 => "Hero",
        9 => "Structure",
        _ => "None",
    }
}

/// Live GameConfiguration._mainGameConfig DamageReductionPerArmor / MinimumIncomingDamageRatio.
pub fn rules(sh: &Shared) -> Rules {
    let mut r = Rules::default();
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return r };
    let Some(cls) = sh.find_class("Configs.Configurations.GameConfiguration") else { return r };
    let Some(f) = cls.fields.iter().find(|f| f.is_static && f.name == "_mainGameConfig") else { return r };
    let sb = static_base(api, cls.ptr);
    let Some(cfg) = (sb != 0).then(|| mem::read_ptr(sb + f.offset)).flatten().filter(|&p| p != 0) else { return r };
    let c = Ctx::new(sh, api, ix);
    if let Some(v) = c.f32(cfg, "<DamageReductionPerArmor>k__BackingField").filter(|v| (0.0..=1.0).contains(v)) {
        r.per_armor = v;
    }
    if let Some(v) = c.f32(cfg, "<MinimumIncomingDamageRatio>k__BackingField").filter(|v| (0.0..=1.0).contains(v)) {
        r.min_ratio = v;
    }
    r
}

/// One weapon's raw data and derived DPS, for reports.
pub fn wdesc(w: &Weapon) -> String {
    format!(
        "{} [{} dmg {:.0}{} cd {:.2}{} -> dps {:.1}, ap {:.0}, inv-pen {:.2}, range {:.0}, type {}, ext 0x{:X}, dps-field {:.1}, eff {}{}{}]",
        w.name,
        if w.melee { "melee" } else { "ranged" },
        w.damage,
        if w.blast > 0.0 { format!("+{:.0} blast", w.blast) } else { String::new() },
        w.cooldown,
        if w.per_minute { " per-minute" } else { "" },
        w.dps,
        w.ap,
        w.inv_pen,
        w.range,
        w.kind,
        w.extensions,
        w.dps_field,
        w.eff.len(),
        if w.projectile.is_empty() { String::new() } else { format!(", projectile {}", w.projectile) },
        if w.area { ", has AreaOfEffect" } else { "" }
    )
}

fn armor_mult(r: Rules, ap: f32, armor: f32) -> f32 {
    let diff = (armor - ap.max(0.0)).max(0.0);
    (1.0 - (diff * r.per_armor).clamp(0.0, 1.0)).max(r.min_ratio)
}

/// Expected damage per second of one weapon against one target.
pub fn weapon_vs(r: Rules, w: &Weapon, t: &Target) -> f32 {
    let save = t.invuln.clamp(0.0, 1.0) * (1.0 - w.inv_pen.clamp(0.0, 1.0));
    w.dps * w.eff(t.tag) * armor_mult(r, w.ap, t.armor) * (1.0 - save)
}

/// Loadout DPS against one target: ranged and melee weapons are summed separately and the
/// better mode counts (a squad does not shoot and fight at full rate at once).
pub fn loadout_vs(r: Rules, l: &Loadout, t: &Target) -> f32 {
    let (mut ranged, mut melee) = (0.0, 0.0);
    for (w, n) in l {
        let v = weapon_vs(r, w, t) * n;
        if w.melee { melee += v } else { ranged += v }
    }
    f32::max(ranged, melee)
}

/// HP-weighted expected DPS against the whole enemy mix.
pub fn score(r: Rules, l: &Loadout, targets: &[Target]) -> f32 {
    let total: f32 = targets.iter().map(|t| t.hp).sum();
    if total <= 0.0 {
        return 0.0;
    }
    targets.iter().map(|t| t.hp * loadout_vs(r, l, t)).sum::<f32>() / total
}

pub fn effect_score(r: Rules, e: &OptionEffect, targets: &[Target]) -> f32 {
    match e {
        OptionEffect::Full(l) => score(r, l, targets),
        OptionEffect::ModelSwap { add, remove, .. } => score(r, add, targets) - score(r, remove, targets),
    }
}

/// Identifier -> data object registries, resolved once per pass.
pub struct Registry {
    pub units: HashMap<String, usize>,
    pub vehicles: HashMap<String, usize>,
    pub models: HashMap<String, usize>,
}

pub(crate) fn data_by_name(sh: &Shared, class_name: &str) -> Result<HashMap<String, usize>, String> {
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return Err("index not ready".into()) };
    let cls = sh.find_class(class_name).ok_or_else(|| format!("{class_name} not found"))?;
    let parent = unsafe { (api.class_get_parent)(cls.ptr as P) } as usize;
    if parent == 0 {
        return Err(format!("{class_name}: no parent class"));
    }
    let pc = class_full(sh, api, ix, parent).ok_or_else(|| format!("{class_name}: parent unresolved"))?;
    let f = pc.fields.iter().find(|f| f.is_static && f.name == "DataByName").ok_or_else(|| format!("{}: DataByName missing", pc.full_name))?;
    let sb = static_base(api, parent);
    let dict = (sb != 0).then(|| mem::read_ptr(sb + f.offset)).flatten().filter(|&p| p != 0).ok_or_else(|| format!("{class_name}: DataByName null"))?;
    let hdr = ix.layout.object_header;
    let mut out = HashMap::new();
    for (ka, _, va, _) in dict_entries(sh, api, ix, dict)? {
        let (Some(k), Some(v)) = (mem::read_ptr(ka).filter(|&p| p != 0), mem::read_ptr(va).filter(|&p| p != 0)) else { continue };
        if let Some(name) = mem::read_il2cpp_string(k, hdr, 160) {
            out.insert(name, v);
        }
    }
    Ok(out)
}

impl Registry {
    pub fn load(sh: &Shared) -> Result<Registry, String> {
        Ok(Registry {
            units: data_by_name(sh, "KingArt.BattleLib.Data.UnitSimulationData")?,
            vehicles: data_by_name(sh, "KingArt.BattleLib.Data.VehicleSimulationData")?,
            models: data_by_name(sh, "KingArt.BattleLib.Data.ModelSimulationData")?,
        })
    }
}

pub(crate) fn class_name(c: &Ctx, o: usize) -> String {
    c.layout(o).map(|l| l.0.clone()).unwrap_or_default()
}

fn read_weapon(c: &Ctx, wsd: usize) -> Option<Weapon> {
    if c.int(wsd, "Enabled") == Some(0) {
        return None;
    }
    let s = c.obj(wsd, "SharedSimulationData").ok()?;
    let damage = c.f32(s, "_damage").unwrap_or(0.0);
    let blast = c.f32(s, "_areaBlastDamage").unwrap_or(0.0);
    let cooldown = c.f32(s, "_cooldownDuration").unwrap_or(0.0);
    let per_minute = c.int(s, "DamagePerMinute").unwrap_or(0) != 0;
    let dps = if per_minute {
        (damage + blast) / 60.0
    } else if cooldown > 0.05 {
        (damage + blast) / cooldown
    } else {
        damage + blast
    };
    let kind = c.int(s, "Type").unwrap_or(0);
    let mut eff = Vec::new();
    if let Ok(l) = c.obj(s, "_damageEfficiency") {
        if let Ok((_, slots)) = list_items(c.shared(), c.shared().api.get()?, c.shared().index.get()?, l) {
            eff = slots.into_iter().map(|a| mem::read::<f32>(a).unwrap_or(1.0)).collect();
        }
    }
    Some(Weapon {
        name: c.string(s, "<Identifier>k__BackingField").unwrap_or_else(|| "?".into()),
        damage,
        blast,
        cooldown,
        per_minute,
        dps,
        ap: c.int(s, "_armorPenetration").unwrap_or(0) as f32,
        inv_pen: c.f32(s, "_invulnerabilitySavePenetration").unwrap_or(0.0),
        range: c.f32(s, "_maxRange").unwrap_or(0.0),
        melee: kind == 4 || kind == 32,
        kind,
        extensions: c.int(s, "Extensions").unwrap_or(0),
        dps_field: c.f32(s, "DamagePerSec").unwrap_or(0.0),
        projectile: c.string(s, "ProjectileIdentifier").unwrap_or_default(),
        area: c.obj(s, "AreaOfEffect").is_ok(),
        eff,
    })
}

/// Weapons defined on one model/vehicle data object.
pub fn data_weapons(c: &Ctx, data: usize) -> Vec<Weapon> {
    let sh = c.shared();
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return Vec::new() };
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    if let Ok(d) = c.obj(data, "WeaponSimulationDataDict") {
        for (_, _, va, _) in dict_entries(sh, api, ix, d).unwrap_or_default() {
            if let Some(w) = mem::read_ptr(va).filter(|&p| p != 0) {
                if seen.insert(w) {
                    if let Some(x) = read_weapon(c, w) {
                        out.push(x);
                    }
                }
            }
        }
    }
    if let Ok(l) = c.obj(data, "SystemData") {
        for o in c.list_refs(l).unwrap_or_default() {
            let cn = class_name(c, o);
            // Vehicles keep theirs as WeaponSimulationDataEx (seen on the Warboss).
            if (cn.ends_with(".WeaponSimulationData") || cn.ends_with(".WeaponSimulationDataEx")) && seen.insert(o) {
                if let Some(x) = read_weapon(c, o) {
                    out.push(x);
                }
            }
        }
    }
    out
}

/// Whole-unit loadout: every model and vehicle entry × its BaseAmount.
pub fn unit_loadout(c: &Ctx, reg: &Registry, unit_data: usize) -> Loadout {
    let mut out = Vec::new();
    for (field, id_field, map) in [("Models", "ModelDataIdentifier", &reg.models), ("Vehicles", "VehicleDataIdentifier", &reg.vehicles)] {
        let Ok(arr) = c.obj(unit_data, field) else { continue };
        for e in c.array_refs(arr) {
            let n = c.int(e, "BaseAmount").unwrap_or(1).max(1) as f32;
            let Some(d) = c.string(e, id_field).and_then(|id| map.get(&id).copied()) else { continue };
            for w in data_weapons(c, d) {
                out.push((w, n));
            }
        }
    }
    out
}

/// What an upgrade option does to the unit's weapons. Err = not scorable as damage.
pub fn option_effect(c: &Ctx, reg: &Registry, option_model: usize) -> Result<OptionEffect, String> {
    let data = c.obj(option_model, "_data")?;
    let fx = c.obj(data, "UpgradeEffects")?;
    let mut result: Option<OptionEffect> = None;
    for e in c.array_refs(fx) {
        let cls = class_name(c, e);
        let short = cls.rsplit('.').next().unwrap_or(&cls).to_string();
        match short.as_str() {
            "ConvertUnitActionConfigSimulationData" => {
                let id = c.string(e, "UnitIdentifier").unwrap_or_default();
                let d = reg.units.get(&id).copied().ok_or_else(|| format!("unit data {id} not found"))?;
                result = Some(OptionEffect::Full(unit_loadout(c, reg, d)));
            }
            "ReplaceVehicleEnableDisableSubMeshesActionConfigSimulationData" => {
                let id = c.string(e, "VehicleIdentifier").unwrap_or_default();
                let d = reg.vehicles.get(&id).copied().ok_or_else(|| format!("vehicle data {id} not found"))?;
                result = Some(OptionEffect::Full(data_weapons(c, d).into_iter().map(|w| (w, 1.0)).collect()));
            }
            "ReplaceModelInUnitActionConfigSimulationData" => {
                let id = c.string(e, "ReplacementModelIdentifier").unwrap_or_default();
                let d = reg.models.get(&id).copied().ok_or_else(|| format!("model data {id} not found"))?;
                let add: Loadout = data_weapons(c, d).into_iter().map(|w| (w, 1.0)).collect();
                let hdr = c.shared().index.get().map(|ix| ix.layout.object_header).unwrap_or(0x10);
                let affected: Vec<String> = c
                    .obj(e, "AffectedModelIdentifiers")
                    .ok()
                    .and_then(|l| c.list_refs(l).ok())
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|p| mem::read_il2cpp_string(p, hdr, 160))
                    .collect();
                let remove: Loadout = affected
                    .first()
                    .and_then(|m| reg.models.get(m).copied())
                    .map(|d| data_weapons(c, d).into_iter().map(|w| (w, 1.0)).collect())
                    .unwrap_or_default();
                result = Some(OptionEffect::ModelSwap { add, remove, affected });
            }
            "EnableDisableSubMeshesActionConfigSimulationData" => {}
            other => return Err(format!("not a weapon choice ({other})")),
        }
    }
    result.ok_or_else(|| "no weapon effect".into())
}

/// Enemy units from the ENEMY snapshot as scoring targets.
pub fn enemy_targets(sh: &Shared, own_slot: i64) -> Result<Vec<Target>, String> {
    let e = crate::enemy::build_snapshot(sh, own_slot);
    if !e.error.is_empty() {
        return Err(e.error);
    }
    Ok(e.players
        .iter()
        .flat_map(|p| p.units.iter())
        .filter_map(|u| {
            let (cur, _) = u.health?;
            (cur > 0.0).then(|| Target { name: u.identifier.clone(), hp: cur, armor: u.armor, tag: u.tag, invuln: u.invuln })
        })
        .collect())
}

/// Read-only report: enemy mix, data self-check, and every multi-choice slot's option scores.
pub fn report(sh: &Shared) -> String {
    let mut s = String::new();
    let Some(p) = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0) else {
        return "no battle / local slot unknown yet\n".into();
    };
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return "index not ready\n".into() };
    let c = Ctx::new(sh, api, ix);
    let r = rules(sh);
    let _ = writeln!(s, "rules: DamageReductionPerArmor {} MinimumIncomingDamageRatio {}", r.per_armor, r.min_ratio);
    let reg = match Registry::load(sh) {
        Ok(x) => x,
        Err(e) => return format!("{s}registry: {e}\n"),
    };
    let _ = writeln!(s, "registries: units {} vehicles {} models {}", reg.units.len(), reg.vehicles.len(), reg.models.len());
    let ui = match UiRegistry::load(sh) {
        Ok(x) => x,
        Err(e) => return format!("{s}ui registry: {e}\n"),
    };
    let _ = writeln!(s, "HUD rating registries: ModelData {} VehicleData {} UpgradeData {}", ui.models.len(), ui.vehicles.len(), ui.upgrades.len());

    // Self-check: our own units' live _data is the registry entry under their identifier.
    let units = crate::units::build_snapshot(sh, p.slot);
    let (mut ok, mut total) = (0, 0);
    for u in &units.rows {
        let Ok(d) = c.obj(u.addr, "_data") else { continue };
        total += 1;
        if c.string(d, "<Identifier>k__BackingField").and_then(|id| reg.units.get(&id).copied()) == Some(d) {
            ok += 1;
        }
    }
    let _ = writeln!(s, "self-check: DataByName[unit._data.Identifier] == unit._data for {ok}/{total} of our units");

    match enemy_targets(sh, p.slot) {
        Err(e) => {
            let _ = writeln!(s, "enemy: {e}");
        }
        Ok(t) => {
            let total_hp: f32 = t.iter().map(|x| x.hp).sum();
            let _ = writeln!(s, "enemy mix: {} units, {total_hp:.0} HP", t.len());
            let mut by_tag: HashMap<i64, (usize, f32, f32, f32)> = HashMap::new();
            for x in &t {
                let e = by_tag.entry(x.tag).or_default();
                e.0 += 1;
                e.1 += x.hp;
                e.2 += x.armor * x.hp;
                e.3 += x.invuln * x.hp;
            }
            let mut tags: Vec<_> = by_tag.into_iter().collect();
            tags.sort_by(|a, b| b.1 .1.partial_cmp(&a.1 .1).unwrap_or(std::cmp::Ordering::Equal));
            for (tag, (n, hp, ar, inv)) in tags {
                let _ = writeln!(
                    s,
                    "  {:<14} {:>3} units {:>7.0} HP ({:>4.0}%)  avg armour {:.1}  avg invuln {:.0}%",
                    tag_name(tag),
                    n,
                    hp,
                    hp / total_hp.max(1.0) * 100.0,
                    ar / hp.max(1.0),
                    inv / hp.max(1.0) * 100.0
                );
            }
            let shares = class_shares(&t);
            let _ = writeln!(
                s,
                "  HP share by HUD rating class: {}",
                (0..4).map(|i| format!("{} {:.0}%", RATING_NAMES[i], shares[i] * 100.0)).collect::<Vec<_>>().join(", ")
            );
            let mut big = t.clone();
            big.sort_by(|a, b| b.hp.partial_cmp(&a.hp).unwrap_or(std::cmp::Ordering::Equal));
            for x in big.iter().take(6) {
                let _ = writeln!(s, "  biggest: {:<40} {:>6.0} HP  {} armour {:.0} invuln {:.0}%", x.name, x.hp, tag_name(x.tag), x.armor, x.invuln * 100.0);
            }
            // Our units' current loadouts (compare with the dossier's weapon list).
            let _ = writeln!(s, "our loadouts (base data):");
            let mut seen = std::collections::HashSet::new();
            for u in &units.rows {
                let Ok(d) = c.obj(u.addr, "_data") else { continue };
                if !seen.insert(d) {
                    continue;
                }
                let l = unit_loadout(&c, &reg, d);
                let names: Vec<String> = l.iter().map(|(w, n)| format!("{}x{n:.0}", w.name)).collect();
                let (ur, ok, total) = unit_rating(&c, &ui, d);
                let _ = writeln!(
                    s,
                    "  {:<40} HUD rating [{:.0} / {:.0} / {:.0} / {:.0}] ({ok}/{total} members rated)  dps-model {:>6.1}  [{}]",
                    u.identifier,
                    ur[0],
                    ur[1],
                    ur[2],
                    ur[3],
                    score(r, &l, &t),
                    names.join(", ")
                );
                if l.is_empty() {
                    // Diagnostics: where does this unit's data keep its weapons?
                    if let Ok(arr) = c.obj(d, "Vehicles") {
                        for e in c.array_refs(arr) {
                            let id = c.string(e, "VehicleDataIdentifier").unwrap_or_default();
                            let classes: Vec<String> = reg
                                .vehicles
                                .get(&id)
                                .and_then(|&v| c.obj(v, "SystemData").ok())
                                .and_then(|l| c.list_refs(l).ok())
                                .unwrap_or_default()
                                .into_iter()
                                .map(|o| class_name(&c, o).rsplit('.').next().unwrap_or("").to_string())
                                .collect();
                            let _ = writeln!(s, "    vehicle {id}: SystemData classes {:?}", classes);
                        }
                    }
                }
            }
            // Multi-choice slots.
            let ws = crate::wargear::build_snapshot(sh, p.slot);
            let _ = writeln!(s, "multi-choice slots:");
            let opt_models = option_models(&c, p.slot);
            for e in &ws.entities {
                for sl in &e.slots {
                    let shown: Vec<_> = sl.options.iter().filter(|o| o.status != 1).collect();
                    if shown.len() < 2 {
                        continue;
                    }
                    let _ = writeln!(
                        s,
                        "  {}{} entity {} slot {} {} ({}, {})",
                        e.name,
                        if e.is_hero { " [COMMANDER: yours, smart skips it]" } else { "" },
                        e.entity_id,
                        sl.id,
                        sl.tag,
                        crate::wargear::slot_type_name(sl.slot_type),
                        if sl.state == crate::wargear::SLOT_FREE { "free" } else { "filled" }
                    );
                    let cur = units
                        .rows
                        .iter()
                        .find(|u| u.entity_id == e.entity_id)
                        .and_then(|u| c.obj(u.addr, "_data").ok())
                        .map(|d| unit_rating(&c, &ui, d).0)
                        .unwrap_or([0.0; 4]);
                    for o in shown {
                        let rating = match opt_models.get(&o.id).map(|&m| option_rating(&c, &reg, &ui, m, cur)) {
                            Some(Ok((d, how))) => format!(
                                "SCORE {:>7.1}  HUD delta [{:.0} / {:.0} / {:.0} / {:.0}] ({how})",
                                rating_score(d, shares),
                                d[0],
                                d[1],
                                d[2],
                                d[3]
                            ),
                            Some(Err(why)) => format!("unscorable: {why}"),
                            None => "option model not found".into(),
                        };
                        let _ = writeln!(s, "    #{:<4} {:<44} {}{}", o.id, o.identifier, if o.status == 2 { "[locked] " } else { "" }, rating);
                        let verdict = match opt_models.get(&o.id).map(|&m| option_effect(&c, &reg, m)) {
                            Some(Ok(fx)) => {
                                let (kind, detail) = match &fx {
                                    OptionEffect::Full(l) => ("full", l.iter().map(|(w, n)| format!("{}x{n:.0}", wdesc(w))).collect::<Vec<_>>().join("; ")),
                                    OptionEffect::ModelSwap { add, remove, affected } => (
                                        "swap",
                                        format!(
                                            "affected {:?} +[{}] -[{}]",
                                            affected,
                                            add.iter().map(|(w, _)| wdesc(w)).collect::<Vec<_>>().join("; "),
                                            remove.iter().map(|(w, _)| w.name.clone()).collect::<Vec<_>>().join("; ")
                                        ),
                                    ),
                                };
                                format!("score {:>7.1} ({kind}) {detail}", effect_score(r, &fx, &t))
                            }
                            Some(Err(why)) => format!("unscorable: {why}"),
                            None => "option model not found".into(),
                        };
                        let _ = writeln!(s, "          dps-model (diagnostic): {verdict}");
                    }
                }
            }
        }
    }
    s
}

/// Option id -> UpgradeOptionModel for our slot (by each model's own <ModelId>).
pub fn option_models(c: &Ctx, slot: i64) -> HashMap<i64, usize> {
    let mut out = HashMap::new();
    let sh = c.shared();
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return out };
    let Ok(battle) = battle_root(sh, api) else { return out };
    let Ok(dict) = c.obj(battle, "_upgradeSystem").and_then(|u| c.obj(u, "_upgradeOptions")) else { return out };
    for (ka, kf, va, _) in dict_entries(sh, api, ix, dict).unwrap_or_default() {
        let key = match kf.kind {
            crate::index::Kind::Enum(sz, sg, _) => crate::index::read_int(ka, sz, sg),
            _ => mem::read::<i32>(ka).map(i64::from),
        };
        if key != Some(slot) {
            continue;
        }
        let Some(pool) = mem::read_ptr(va).filter(|&p| p != 0) else { continue };
        let Ok(entries) = c.obj(pool, "_entries") else { continue };
        for o in c.list_refs(entries).unwrap_or_default() {
            if let Some(id) = c.int(o, "<ModelId>k__BackingField") {
                out.insert(id, o);
            }
        }
    }
    out
}

/// Scores needed by the smart auto-buy pass. Scored with the game's HUD damage ratings
/// (UIBalancingData), weighted by the enemy's HP share per rating class. A score is the change
/// the option makes to that unit, so "beats current" means > 0.
#[derive(Clone, Debug, Default)]
pub struct SmartEval {
    pub error: String,
    pub total_hp: f32,
    pub enemies: usize,
    /// (entity id, option id) -> score, or why it is not scorable
    pub scores: HashMap<(i64, i64), Result<f32, String>>,
}

pub fn smart_eval(sh: &Shared, slot: i64, wanted: &[(i64, i64)]) -> SmartEval {
    let mut ev = SmartEval::default();
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else {
        ev.error = "index not ready".into();
        return ev;
    };
    let targets = match enemy_targets(sh, slot) {
        Ok(t) => t,
        Err(e) => {
            ev.error = format!("enemy: {e}");
            return ev;
        }
    };
    ev.enemies = targets.len();
    ev.total_hp = targets.iter().map(|t| t.hp).sum();
    let shares = class_shares(&targets);
    let (reg, ui) = match (Registry::load(sh), UiRegistry::load(sh)) {
        (Ok(r), Ok(u)) => (r, u),
        (Err(e), _) | (_, Err(e)) => {
            ev.error = format!("registry: {e}");
            return ev;
        }
    };
    let c = Ctx::new(sh, api, ix);
    let models = option_models(&c, slot);
    let units = crate::units::build_snapshot(sh, slot);
    let mut current: HashMap<i64, Rating> = HashMap::new();
    for &(eid, id) in wanted {
        let cur = *current.entry(eid).or_insert_with(|| {
            units
                .rows
                .iter()
                .find(|u| u.entity_id == eid)
                .and_then(|u| c.obj(u.addr, "_data").ok())
                .map(|d| unit_rating(&c, &ui, d).0)
                .unwrap_or([0.0; 4])
        });
        let v = match models.get(&id) {
            None => Err("option model not found".to_string()),
            Some(&m) => option_rating(&c, &reg, &ui, m, cur).map(|(d, _)| rating_score(d, shares)),
        };
        ev.scores.insert((eid, id), v);
    }
    ev
}

// ---------------------------------------------------------------------------------------------
// Game ratings (the HUD's own numbers). KingArt.Data.ModelData / VehicleData carry
// `UIBalancingData` (min/max damage vs LightInfantry, HeavyInfantry, Vehicle, Structure) and
// KingArt.Data.UpgradeData carries `VisualBalancingModifiers` (deltas, optionally percentages)
// plus `SimulationData` (the UpgradeSimulationData our option models point at). The HUD's upgrade
// tooltip (UpgradeItemViewModel.CalculateDamageDeltas, RVA 0xB2D060) sums these through
// AddBalancingToDamageArrays / ApplyModifierToDamageArrays. Registries: the static
// AbstractScriptableData<T>.DataByName on each type's base class.

/// Rating classes the HUD uses: 0 light infantry, 1 heavy infantry, 2 vehicle, 3 structure.
pub fn rating_class(tag: i64) -> usize {
    match tag {
        3 | 7 | 8 => 1,
        4..=6 => 2,
        9 => 3,
        _ => 0,
    }
}

pub const RATING_NAMES: [&str; 4] = ["light inf", "heavy inf", "vehicle", "structure"];

/// Average of min/max per rating class.
pub type Rating = [f32; 4];

pub struct UiRegistry {
    pub models: HashMap<String, usize>,
    pub vehicles: HashMap<String, usize>,
    pub upgrades: HashMap<String, usize>,
}

impl UiRegistry {
    pub fn load(sh: &Shared) -> Result<UiRegistry, String> {
        Ok(UiRegistry {
            models: data_by_name(sh, "KingArt.Data.ModelData")?,
            vehicles: data_by_name(sh, "KingArt.Data.VehicleData")?,
            upgrades: data_by_name(sh, "KingArt.Data.UpgradeData")?,
        })
    }
}

fn balancing(c: &Ctx, data: usize) -> Option<Rating> {
    let b = c.obj(data, "UIBalancingData").ok()?;
    let v = |n: &str| c.int(b, n).unwrap_or(0) as f32;
    Some([
        (v("LightInfantryMinDamage") + v("LightInfantryMaxDamage")) / 2.0,
        (v("HeavyInfantryMinDamage") + v("HeavyInfantryMaxDamage")) / 2.0,
        (v("VehicleMinDamage") + v("VehicleMaxDamage")) / 2.0,
        (v("StructureMinDamage") + v("StructureMaxDamage")) / 2.0,
    ])
}

fn add(a: Rating, b: Rating, k: f32) -> Rating {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k, a[3] + b[3] * k]
}

/// Rating of a model or vehicle identifier.
pub fn member_rating(c: &Ctx, ui: &UiRegistry, id: &str) -> Option<Rating> {
    ui.models.get(id).or_else(|| ui.vehicles.get(id)).and_then(|&d| balancing(c, d))
}

/// Rating of a whole unit (every model/vehicle entry × BaseAmount), plus how many members resolved.
pub fn unit_rating(c: &Ctx, ui: &UiRegistry, unit_data: usize) -> (Rating, usize, usize) {
    let mut r = [0.0; 4];
    let (mut ok, mut total) = (0, 0);
    for (field, id_field) in [("Models", "ModelDataIdentifier"), ("Vehicles", "VehicleDataIdentifier")] {
        let Ok(arr) = c.obj(unit_data, field) else { continue };
        for e in c.array_refs(arr) {
            total += 1;
            let n = c.int(e, "BaseAmount").unwrap_or(1).max(1) as f32;
            if let Some(m) = c.string(e, id_field).and_then(|id| member_rating(c, ui, &id)) {
                ok += 1;
                r = add(r, m, n);
            }
        }
    }
    (r, ok, total)
}

/// The HUD-style damage change an option causes, per rating class, and how it was derived.
pub fn option_rating(c: &Ctx, reg: &Registry, ui: &UiRegistry, option_model: usize, current: Rating) -> Result<(Rating, String), String> {
    let ident = c.string(option_model, "<Identifier>k__BackingField").unwrap_or_default();
    let data = c.obj(option_model, "_data")?;
    let fx = c.obj(data, "UpgradeEffects")?;
    let mut delta = [0.0; 4];
    let mut how = Vec::new();
    let mut weapon_effect = false;
    for e in c.array_refs(fx) {
        let cls = class_name(c, e);
        let short = cls.rsplit('.').next().unwrap_or(&cls).to_string();
        match short.as_str() {
            "ConvertUnitActionConfigSimulationData" => {
                let id = c.string(e, "UnitIdentifier").unwrap_or_default();
                let d = reg.units.get(&id).copied().ok_or_else(|| format!("unit data {id} not found"))?;
                let (r, ok, total) = unit_rating(c, ui, d);
                if ok == 0 {
                    return Err(format!("no ratings for {id} ({ok}/{total} members)"));
                }
                delta = add(delta, add(r, current, -1.0), 1.0);
                how.push(format!("convert -> {id}"));
                weapon_effect = true;
            }
            "ReplaceVehicleEnableDisableSubMeshesActionConfigSimulationData" => {
                let id = c.string(e, "VehicleIdentifier").unwrap_or_default();
                let r = member_rating(c, ui, &id).ok_or_else(|| format!("no rating for vehicle {id}"))?;
                delta = add(delta, add(r, current, -1.0), 1.0);
                how.push(format!("vehicle -> {id}"));
                weapon_effect = true;
            }
            "ReplaceModelInUnitActionConfigSimulationData" => {
                let id = c.string(e, "ReplacementModelIdentifier").unwrap_or_default();
                let r = member_rating(c, ui, &id).ok_or_else(|| format!("no rating for model {id}"))?;
                let hdr = c.shared().index.get().map(|ix| ix.layout.object_header).unwrap_or(0x10);
                let affected: Vec<String> = c
                    .obj(e, "AffectedModelIdentifiers")
                    .ok()
                    .and_then(|l| c.list_refs(l).ok())
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|p| mem::read_il2cpp_string(p, hdr, 160))
                    .collect();
                let old = affected.first().and_then(|a| member_rating(c, ui, a)).unwrap_or([0.0; 4]);
                delta = add(delta, add(r, old, -1.0), 1.0);
                how.push(format!("model {} -> {id}", affected.first().map(|s| s.as_str()).unwrap_or("?")));
                weapon_effect = true;
            }
            _ => {}
        }
    }
    // The upgrade's own HUD modifiers.
    if let Some(&ud) = ui.upgrades.get(&ident) {
        if let Ok(m) = c.obj(ud, "VisualBalancingModifiers") {
            let v = |n: &str| c.int(m, n).unwrap_or(0) as f32;
            let md = [
                (v("LightInfantryMinDamageDelta") + v("LightInfantryMaxDamageDelta")) / 2.0,
                (v("HeavyInfantryMinDamageDelta") + v("HeavyInfantryMaxDamageDelta")) / 2.0,
                (v("VehicleMinDamageDelta") + v("VehicleMaxDamageDelta")) / 2.0,
                (v("StructureMinDamageDelta") + v("StructureMaxDamageDelta")) / 2.0,
            ];
            if md.iter().any(|x| *x != 0.0) {
                if c.int(m, "IsPercentage").unwrap_or(0) != 0 {
                    delta = add(delta, [current[0] * md[0] / 100.0, current[1] * md[1] / 100.0, current[2] * md[2] / 100.0, current[3] * md[3] / 100.0], 1.0);
                    how.push(format!("modifier {md:?}%"));
                } else {
                    delta = add(delta, md, 1.0);
                    how.push(format!("modifier {md:?}"));
                }
                weapon_effect = true;
            }
        }
    } else {
        how.push("no UpgradeData".into());
    }
    if !weapon_effect {
        return Err("no damage change (not a weapon choice)".into());
    }
    Ok((delta, how.join(", ")))
}

/// Enemy HP share per rating class.
pub fn class_shares(targets: &[Target]) -> Rating {
    let mut w = [0.0; 4];
    let total: f32 = targets.iter().map(|t| t.hp).sum();
    if total <= 0.0 {
        return w;
    }
    for t in targets {
        w[rating_class(t.tag)] += t.hp / total;
    }
    w
}

pub fn rating_score(delta: Rating, shares: Rating) -> f32 {
    (0..4).map(|i| delta[i] * shares[i]).sum()
}
