//! Resource-point upgrades (worker thread, read-only): what each listening-post option at a
//! requisition point builds, and what that structure produces, from the game's data.
//!   UpgradeOptionModel._data (UpgradeSimulationData).UpgradeEffects[]
//!     ReplaceStructureActionConfigSimulationData.ReplaceStructureSimulationDatas
//!       [ {StructureIdentifier, Faction} ]
//!   StructureSimulationData (AbstractSimulationData<T>.DataByName)
//!     .SystemData: ResourceProducerSimulationData {TypeOfResource, _amount}
//!     .StructureSimPhases: StructurePhaseSimulationData {_maxHealth, _armor}

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::dossier::Ctx;
use crate::shared::Shared;
use crate::wargear::resource_short;
use crate::weapondata::class_name;

#[derive(Clone, Debug, Default)]
pub struct Built {
    pub structure: String,
    pub faction: i64,
    /// (ResourceType, _amount) of every ResourceProducerSimulationData entry.
    pub produces: Vec<(i64, f32)>,
    pub max_health: i64,
    pub armor: i64,
    pub systems: Vec<String>,
}

/// What an upgrade option builds (ReplaceStructure effects), or why that is unknown.
pub fn option_builds(c: &Ctx, structures: &HashMap<String, usize>, option_model: usize) -> Result<Vec<Built>, String> {
    let data = c.obj(option_model, "_data")?;
    let fx = c.obj(data, "UpgradeEffects")?;
    let mut out = Vec::new();
    for e in c.array_refs(fx) {
        if !class_name(c, e).ends_with(".ReplaceStructureActionConfigSimulationData") {
            continue;
        }
        let Ok(list) = c.obj(e, "ReplaceStructureSimulationDatas") else { continue };
        for r in c.list_refs(list).unwrap_or_default() {
            let id = c.string(r, "StructureIdentifier").unwrap_or_default();
            let mut b = Built { structure: id.clone(), faction: c.int(r, "Faction").unwrap_or(-9), ..Default::default() };
            if let Some(&sd) = structures.get(&id) {
                for o in c.obj(sd, "SystemData").ok().and_then(|l| c.list_refs(l).ok()).unwrap_or_default() {
                    let cn = class_name(c, o);
                    let short = cn.rsplit('.').next().unwrap_or(&cn).to_string();
                    if short == "ResourceProducerSimulationData" {
                        b.produces.push((c.int(o, "TypeOfResource").unwrap_or(-1), c.f32(o, "_amount").unwrap_or(f32::NAN)));
                    }
                    b.systems.push(short);
                }
                if let Some(last) = c.obj(sd, "StructureSimPhases").ok().and_then(|l| c.list_refs(l).ok()).and_then(|v| v.last().copied()) {
                    b.max_health = c.int(last, "_maxHealth").unwrap_or(-1);
                    b.armor = c.int(last, "_armor").unwrap_or(-1);
                }
            }
            out.push(b);
        }
    }
    if out.is_empty() { Err("no ReplaceStructure effect".into()) } else { Ok(out) }
}

/// Registries needed to judge resource-point options.
pub struct Regs {
    pub structures: HashMap<String, usize>,
    pub upgrades: HashMap<String, usize>,
    /// Our slot's option models by identifier: (option id, status).
    pub pool: HashMap<String, (i64, i64)>,
    /// Our Faction literal (1 SpaceMarine, 2 Ork, 3 Necron, 4 AdeptusMechanicus, 5 ImperialGuard).
    pub own_faction: i64,
}

impl Regs {
    pub fn load(c: &Ctx, slot: i64) -> Result<Regs, String> {
        let sh = c.shared();
        let models = crate::weapondata::option_models(c, slot);
        let mut pool = HashMap::new();
        for (&id, &m) in &models {
            if let Some(ident) = c.string(m, "<Identifier>k__BackingField") {
                pool.insert(ident, (id, c.int(m, "<Status>k__BackingField").unwrap_or(-1)));
            }
        }
        Ok(Regs {
            structures: crate::weapondata::data_by_name(sh, "KingArt.BattleLib.Data.StructureSimulationData")?,
            upgrades: crate::weapondata::data_by_name(sh, "KingArt.BattleLib.Data.UpgradeSimulationData")?,
            pool,
            own_faction: sh
                .player
                .lock()
                .ok()
                .and_then(|p| p.clone())
                .map(|p| match p.faction.as_str() {
                    "SpaceMarine" => 1,
                    "Ork" => 2,
                    "Necron" => 3,
                    "AdeptusMechanicus" => 4,
                    "ImperialGuard" => 5,
                    _ => -1,
                })
                .unwrap_or(-1),
        })
    }
}

fn req_income(b: &Built) -> f32 {
    b.produces.iter().filter(|(t, _)| *t == 0).map(|x| x.1).filter(|v| v.is_finite()).sum()
}

fn built_of(c: &Ctx, regs: &Regs, structure: &str) -> Built {
    let mut b = Built { structure: structure.to_string(), ..Default::default() };
    if let Some(&sd) = regs.structures.get(structure) {
        for o in c.obj(sd, "SystemData").ok().and_then(|l| c.list_refs(l).ok()).unwrap_or_default() {
            let cn = class_name(c, o);
            let short = cn.rsplit('.').next().unwrap_or(&cn).to_string();
            if short == "ResourceProducerSimulationData" {
                b.produces.push((c.int(o, "TypeOfResource").unwrap_or(-1), c.f32(o, "_amount").unwrap_or(f32::NAN)));
            }
            b.systems.push(short);
        }
        if let Some(last) = c.obj(sd, "StructureSimPhases").ok().and_then(|l| c.list_refs(l).ok()).and_then(|v| v.last().copied()) {
            b.max_health = c.int(last, "_maxHealth").unwrap_or(-1);
            b.armor = c.int(last, "_armor").unwrap_or(-1);
        }
    }
    b
}

/// Upgrade identifiers offered on a structure (its UpgradeSlotsSimulationData).
fn structure_upgrades(c: &Ctx, regs: &Regs, structure: &str) -> Vec<String> {
    let Some(&sd) = regs.structures.get(structure) else { return Vec::new() };
    let mut out = Vec::new();
    for o in c.obj(sd, "SystemData").ok().and_then(|l| c.list_refs(l).ok()).unwrap_or_default() {
        if !class_name(c, o).ends_with(".UpgradeSlotsSimulationData") {
            continue;
        }
        let Ok(slots) = c.obj(o, "UpgradeSlots") else { continue };
        for sl in c.array_refs(slots) {
            for uo in c.obj(sl, "AvailableUpgradeOptions").ok().and_then(|l| c.list_refs(l).ok()).unwrap_or_default() {
                if let Some(id) = c.string(uo, "UpgradeDataIdentifier") {
                    out.push(id);
                }
            }
        }
    }
    out
}

/// Structures an upgrade (by identifier) replaces its owner with.
fn upgrade_replaces(c: &Ctx, regs: &Regs, upgrade: &str) -> Vec<String> {
    let Some(&ud) = regs.upgrades.get(upgrade) else { return Vec::new() };
    let Ok(fx) = c.obj(ud, "UpgradeEffects") else { return Vec::new() };
    let mut out = Vec::new();
    for e in c.array_refs(fx) {
        if !class_name(c, e).ends_with(".ReplaceStructureActionConfigSimulationData") {
            continue;
        }
        for r in c.obj(e, "ReplaceStructureSimulationDatas").ok().and_then(|l| c.list_refs(l).ok()).unwrap_or_default() {
            if let Some(id) = c.string(r, "StructureIdentifier") {
                out.push(id);
            }
        }
    }
    out
}

/// A post's value: requisition income it can reach through upgrades we can buy (not Hidden in
/// our option pool), how many such upgrades lie on the way, and its toughness.
#[derive(Clone, Debug, Default)]
pub struct PostValue {
    pub structure: String,
    pub faction: i64,
    pub base_income: f32,
    pub best_income: f32,
    pub upgrades: usize,
    pub path: Vec<String>,
    pub eff_hp: f32,
    pub hp: i64,
    pub armor: i64,
}

fn walk_post(c: &Ctx, regs: &Regs, structure: &str, depth: usize, v: &mut PostValue, path: &mut Vec<String>) {
    let b = built_of(c, regs, structure);
    let inc = req_income(&b);
    if inc > v.best_income || (inc == v.best_income && path.len() > v.path.len()) {
        v.best_income = inc;
        v.path = path.clone();
    }
    if depth >= 4 {
        return;
    }
    for u in structure_upgrades(c, regs, structure) {
        let available = regs.pool.get(&u).is_some_and(|&(_, st)| st != 1);
        if !available {
            continue;
        }
        v.upgrades += 1;
        for next in upgrade_replaces(c, regs, &u) {
            path.push(u.clone());
            walk_post(c, regs, &next, depth + 1, v, path);
            path.pop();
        }
    }
}

pub fn post_value(c: &Ctx, regs: &Regs, option_model: usize) -> Result<PostValue, String> {
    let builds = option_builds(c, &regs.structures, option_model)?;
    let b = builds.into_iter().next().ok_or("builds nothing")?;
    let mut v = PostValue {
        structure: b.structure.clone(),
        faction: b.faction,
        base_income: req_income(&b),
        hp: b.max_health,
        armor: b.armor,
        // Damage taken against AP 0 shrinks by 8% per armour point (GAME_NOTES), floored at 10%.
        eff_hp: b.max_health.max(0) as f32 / (1.0 - (0.08 * b.armor.max(0) as f32).min(0.9)),
        ..Default::default()
    };
    let mut path = Vec::new();
    walk_post(c, regs, &b.structure, 0, &mut v, &mut path);
    Ok(v)
}

/// The best listening post among `options` (id, cost): most reachable requisition income; on a
/// tie our own faction's post (its upgrades are the ones we are known to buy), then most upgrades
/// we can buy on it, then effective HP, then the cheapest (req + 3 x power + other resources).
/// Err = not a listening-post choice.
pub fn best_post(c: &Ctx, regs: &Regs, options: &[(i64, Vec<(i64, f32)>)]) -> Result<(i64, String), String> {
    let models = crate::weapondata::option_models(c, c_slot(c)?);
    let mut scored: Vec<(i64, PostValue, f32)> = Vec::new();
    for (id, cost) in options {
        let m = *models.get(id).ok_or_else(|| format!("option {id} model not found"))?;
        let v = post_value(c, regs, m)?;
        let price: f32 = cost.iter().filter(|(t, _)| *t != 2).map(|(t, a)| if *t == 1 { 3.0 * a } else { *a }).sum();
        scored.push((*id, v, price));
    }
    let own = regs.own_faction;
    let key = |x: &(i64, PostValue, f32)| {
        ((x.1.best_income * 1000.0).round() as i64, (x.1.faction == own) as i64, x.1.upgrades as i64, x.1.eff_hp.round() as i64, -(x.2.round() as i64))
    };
    scored.sort_by_key(|x| std::cmp::Reverse(key(x)));
    let (id, v, _) = scored.first().ok_or("no options")?;
    Ok((
        *id,
        format!(
            "{}{} ({:.0}/min req reachable via {} upgrade(s), eff. HP {:.0})",
            v.structure.trim_start_matches("bdg_"),
            if v.faction == regs.own_faction { ", own faction" } else { "" },
            v.best_income * 60.0,
            v.path.len(),
            v.eff_hp
        ),
    ))
}

fn c_slot(c: &Ctx) -> Result<i64, String> {
    c.shared().player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0).map(|p| p.slot).ok_or_else(|| "no battle".to_string())
}

/// Read-only report: every option of our buildings' slots that builds or upgrades a structure,
/// with what it produces, plus the listening-post comparison.
pub fn report(sh: &Shared) -> String {
    let mut s = String::new();
    let Some(p) = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0) else { return "no battle\n".into() };
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return "index not ready\n".into() };
    let c = Ctx::new(sh, api, ix);
    let regs = match Regs::load(&c, p.slot) {
        Ok(r) => r,
        Err(e) => return format!("registry: {e}\n"),
    };
    let _ = writeln!(s, "registries: {} structures, {} upgrades, {} options in our pool", regs.structures.len(), regs.upgrades.len(), regs.pool.len());
    let models = crate::weapondata::option_models(&c, p.slot);
    let ws = crate::wargear::build_snapshot(sh, p.slot);
    let mut seen = std::collections::HashSet::new();
    for e in ws.entities.iter().filter(|e| e.is_building) {
        for sl in &e.slots {
            let shown: Vec<_> = sl.options.iter().filter(|o| o.status != 1).collect();
            for o in &sl.options {
                if !seen.insert(o.id) {
                    continue;
                }
                let Some(&m) = models.get(&o.id) else { continue };
                let cost: Vec<String> = o.cost.iter().map(|(t, a)| format!("{}:{a:.0}", resource_short(*t))).collect();
                let _ = writeln!(s, "{} slot {} ({}) #{} {} status {} [{}]", e.name, sl.id, sl.tag, o.id, o.identifier, o.status, cost.join(" "));
                match post_value(&c, &regs, m) {
                    Ok(v) => {
                        let b = built_of(&c, &regs, &v.structure);
                        let prod: Vec<String> = b.produces.iter().map(|(t, a)| format!("{} {a}/s", resource_short(*t))).collect();
                        let _ = writeln!(
                            s,
                            "    builds {} (faction {}) produces [{}] base req {:.2}/s hp {} armour {} (eff. HP {:.0}); upgrades we can buy on the way: {}; best reachable req {:.2}/s via [{}]",
                            v.structure,
                            option_builds(&c, &regs.structures, m).ok().and_then(|v| v.first().map(|b| b.faction)).unwrap_or(-9),
                            prod.join(", "),
                            v.base_income,
                            v.hp,
                            v.armor,
                            v.eff_hp,
                            v.upgrades,
                            v.best_income,
                            v.path.join(" -> ")
                        );
                        for u in structure_upgrades(&c, &regs, &v.structure) {
                            let st = regs.pool.get(&u).map(|x| format!("option #{} status {}", x.0, x.1)).unwrap_or_else(|| "not in our pool".into());
                            let fx: Vec<String> = regs
                                .upgrades
                                .get(&u)
                                .and_then(|&ud| c.obj(ud, "UpgradeEffects").ok())
                                .map(|a| c.array_refs(a).into_iter().map(|e| class_name(&c, e).rsplit('.').next().unwrap_or("").to_string()).collect())
                                .unwrap_or_default();
                            let _ = writeln!(
                                s,
                                "      offers {u}: {st}; effects [{}]; replaces with [{}]",
                                fx.join(", "),
                                upgrade_replaces(&c, &regs, &u).join(", ")
                            );
                        }
                    }
                    Err(why) => {
                        let _ = writeln!(s, "    {why}");
                    }
                }
            }
            if shown.len() >= 2 {
                let opts: Vec<(i64, Vec<(i64, f32)>)> = shown.iter().map(|o| (o.id, o.cost.clone())).collect();
                match best_post(&c, &regs, &opts) {
                    Ok((id, why)) => {
                        let _ = writeln!(s, "  => best for {} slot {}: #{id} {why}", e.name, sl.id);
                    }
                    Err(why) => {
                        let _ = writeln!(s, "  => no post choice for {} slot {}: {why}", e.name, sl.id);
                    }
                }
            }
        }
    }
    s
}
