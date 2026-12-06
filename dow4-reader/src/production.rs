//! Unit production data for BUILDINGS > AUTO (worker thread, read-only).
//!   Battle._productionSystem (KingArt.BattleLib.Production.ProductionSystem)
//!     ._entityIdToProducerId   Dictionary<int entityId, ProductionProviderId>
//!     ._producers              DeferredReleaseIndexedPool<ProductionProviderId, Producer>
//!         Producer: _entityId, _battleSlotId, _productionSlots List<ProductionSlot>,
//!         _availableProductionSlots
//!     ._productionOptions      TypedIndexedPool<ProductionOptionId, ProductionOptionModel>
//!         ProductionOptionModel (no own id field): <ProductionProviderId>, <Status> (0 Visible,
//!         1 Hidden, 2 Locked), <LockedReason>, <Identifier> (unit identifier), <IsLimitedUnit>,
//!         <SpawnsBuildingInsteadOfUnit>, <BuildCosts> List<ResourceCost> (inline structs),
//!         <PopulationCost>
//!     ._productionProgress     TypedIndexedPool<ProductionProgressId, ProductionProgressModel>
//!         <ProductionOptionId>, <ProducerEntityId>, <BattleSlotId>, <UnitIdentifier>,
//!         <ProductionProgress> (ticks), <MatureProductionTime>
//! Option and progress ids come from each pool's _activeList and are decoded (index = low 23
//! bits, generation checked against _generations), since the models carry no own id.
//! Self-checks: each producer's own _entityId == its dictionary key; every progress entry's
//! option resolves and that option's Identifier == the entry's UnitIdentifier, and its
//! ProducerEntityId is a known producer.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::dossier::{Ctx, battle_root};
use crate::index::{Kind, read_int};
use crate::player::dict_entries;
use crate::shared::Shared;
use crate::units::list_items;
use crate::wargear::resource_short;
use crate::mem;

#[derive(Clone, Debug, Default)]
pub struct ProdOption {
    pub id: i64,
    pub identifier: String,
    /// 0 Visible, 1 Hidden, 2 Locked
    pub status: i64,
    pub locked_reason: i64,
    pub limited: bool,
    pub spawns_building: bool,
    /// <BuildCosts>: (ResourceType, Amount), base values (stat multipliers not applied).
    pub cost: Vec<(i64, f32)>,
    pub pop: i64,
    /// The cheapest price this slot ever paid for this unit type
    /// (`ProductionSystem._cheapestCostCache[slot][identifier]`, filled by
    /// OnUnitProducedWithCosts); empty when none was built yet. Discounts show here.
    pub paid_min: Vec<(i64, f32)>,
}

#[derive(Clone, Debug, Default)]
pub struct ProdProgress {
    pub option_id: i64,
    pub unit: String,
    pub progress: i64,
    pub time: f32,
}

#[derive(Clone, Debug, Default)]
pub struct ProdBuilding {
    pub entity_id: i64,
    pub provider_id: i64,
    pub name: String,
    /// Structure phase 3 (FinishedStructure).
    pub finished: bool,
    pub slots: i64,
    pub available_slots: i64,
    pub options: Vec<ProdOption>,
    pub in_progress: Vec<ProdProgress>,
}

#[derive(Clone, Debug, Default)]
pub struct ProductionSnapshot {
    pub error: String,
    pub tick: i64,
    pub slot: i64,
    pub producers_total: usize,
    pub producers_matched: usize,
    pub options_total: usize,
    pub options_resolved: usize,
    pub progress_total: usize,
    pub progress_matched: usize,
    /// (progress UnitIdentifier, option Identifier) pairs that did not match, for the report.
    pub progress_mismatch: Vec<(String, String)>,
    pub buildings: Vec<ProdBuilding>,
}

impl ProductionSnapshot {
    pub fn check_ok(&self) -> bool {
        self.producers_matched == self.producers_total && self.options_resolved == self.options_total && self.progress_matched == self.progress_total
    }

    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if !self.error.is_empty() {
            let _ = writeln!(s, "error: {}", self.error);
        }
        let _ = writeln!(
            s,
            "slot {}  tick {}  producers {} | self-check {} (producers {}/{} own _entityId; options {}/{} resolved; progress {}/{} option+identifier+producer)",
            self.slot,
            self.tick,
            self.buildings.len(),
            if self.check_ok() { "ok" } else { "FAILED" },
            self.producers_matched,
            self.producers_total,
            self.options_resolved,
            self.options_total,
            self.progress_matched,
            self.progress_total
        );
        for (u, o) in &self.progress_mismatch {
            let _ = writeln!(s, "  progress mismatch: unit {u} vs option {o}");
        }
        for b in &self.buildings {
            let _ = writeln!(
                s,
                "\n{}  entity {}  provider {}  slots {} available {}{}",
                b.name,
                b.entity_id,
                b.provider_id,
                b.slots,
                b.available_slots,
                if b.finished { "" } else { "  (not finished)" }
            );
            for p in &b.in_progress {
                let _ = writeln!(s, "  producing {} (option {}) progress {} / mature time {:.1}", p.unit, p.option_id, p.progress, p.time);
            }
            for o in &b.options {
                let cost: Vec<String> = o.cost.iter().map(|(t, a)| format!("{}:{a:.0}", resource_short(*t))).collect();
                // ProductionOptionLockedReason literals are not decoded yet: shown raw.
                let status = match o.status {
                    0 => "visible".to_string(),
                    1 => "hidden".to_string(),
                    2 => format!("locked({})", o.locked_reason),
                    _ => "?".to_string(),
                };
                let paid: Vec<String> = o.paid_min.iter().map(|(t, a)| format!("{}:{a:.1}", resource_short(*t))).collect();
                let _ = writeln!(
                    s,
                    "  #{:<9} {:<44} {:<10} pop {:<3} [{}]{}{}{}",
                    o.id,
                    o.identifier,
                    status,
                    o.pop,
                    cost.join(" "),
                    if paid.is_empty() { String::new() } else { format!(" cheapest paid [{}]", paid.join(" ")) },
                    if o.limited { " LIMITED" } else { "" },
                    if o.spawns_building { " SPAWNS-BUILDING" } else { "" }
                );
            }
        }
        s
    }
}

fn kint(kind: Kind, a: usize) -> Option<i64> {
    match kind {
        Kind::Enum(sz, s, _) => read_int(a, sz, s),
        Kind::I4 => mem::read::<i32>(a).map(i64::from),
        Kind::I8 => mem::read::<i64>(a),
        _ => None,
    }
}

/// List<ResourceCost> of inline structs: (TypeOfResource, Amount).
fn list_costs(sh: &Shared, list: usize) -> Vec<(i64, f32)> {
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return Vec::new() };
    let Ok((ecls, slots)) = list_items(sh, api, ix, list) else { return Vec::new() };
    let hdr = ix.layout.object_header;
    let off = |n: &str| ecls.fields.iter().find(|f| !f.is_static && f.name == n).map(|f| (f.offset - hdr, f.kind));
    let (Some((t_off, t_kind)), Some((a_off, _))) = (off("TypeOfResource"), off("Amount")) else { return Vec::new() };
    slots.into_iter().take(16).filter_map(|e| Some((kint(t_kind, e + t_off)?, mem::read::<f32>(e + a_off).filter(|v| v.is_finite())?))).collect()
}

pub fn build_snapshot(sh: &Shared, slot: i64) -> ProductionSnapshot {
    let mut snap = ProductionSnapshot { slot, ..Default::default() };
    if let Err(e) = walk(sh, &mut snap) {
        snap.error = e;
    }
    snap
}

fn walk(sh: &Shared, snap: &mut ProductionSnapshot) -> Result<(), String> {
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else {
        return Err("index not ready".into());
    };
    let c = Ctx::new(sh, api, ix);
    let battle = battle_root(sh, api)?;
    snap.tick = c.int(battle, "_currentTick").unwrap_or(-1);
    let ps = c.obj(battle, "_productionSystem")?;

    // Producers: entity id -> provider id, checked against the producer's own _entityId.
    let ppool = c.obj(ps, "_producers")?;
    let mut producers: HashMap<i64, (i64, usize)> = HashMap::new(); // provider id -> (entity id, producer)
    let mut producer_eids: HashMap<i64, i64> = HashMap::new(); // entity id -> battle slot
    for (ka, kf, va, vf) in dict_entries(sh, api, ix, c.obj(ps, "_entityIdToProducerId")?)? {
        let (Some(eid), Some(pid)) = (kint(kf.kind, ka), kint(vf.kind, va)) else { continue };
        snap.producers_total += 1;
        let Ok(p) = c.pool_get(ppool, pid, None) else { continue };
        if c.int(p, "_entityId") != Some(eid) {
            continue;
        }
        snap.producers_matched += 1;
        producer_eids.insert(eid, c.int(p, "_battleSlotId").unwrap_or(i64::MIN));
        producers.insert(pid, (eid, p));
    }

    // Cheapest prices paid, per unit identifier, for our slot.
    let mut paid: HashMap<String, Vec<(i64, f32)>> = HashMap::new();
    let hdr = ix.layout.object_header;
    if let Ok(cache) = c.obj(ps, "_cheapestCostCache") {
        for (ka, kf, va, _) in dict_entries(sh, api, ix, cache).unwrap_or_default() {
            if kint(kf.kind, ka) != Some(snap.slot) {
                continue;
            }
            let Some(inner) = mem::read_ptr(va).filter(|&p| p != 0) else { continue };
            for (ka2, _, va2, _) in dict_entries(sh, api, ix, inner).unwrap_or_default() {
                let (Some(name), Some(set)) = (mem::read_ptr(ka2).filter(|&p| p != 0).and_then(|p| mem::read_il2cpp_string(p, hdr, 160)), mem::read_ptr(va2).filter(|&p| p != 0))
                else {
                    continue;
                };
                let costs = c.obj(set, "_costs").and_then(|rw| c.obj(rw, "Writable")).map(|l| list_costs(sh, l)).unwrap_or_default();
                if !costs.is_empty() {
                    paid.insert(name, costs);
                }
            }
        }
    }

    // Options, by decoded id from _activeList.
    let opool = c.obj(ps, "_productionOptions")?;
    let mut options: HashMap<i64, (i64, ProdOption)> = HashMap::new(); // option id -> (provider id, option)
    for id in c.list_ints(c.obj(opool, "_activeList")?)? {
        snap.options_total += 1;
        let Ok(o) = c.pool_get(opool, id, None) else { continue };
        let Some(provider) = c.int(o, "<ProductionProviderId>k__BackingField") else { continue };
        snap.options_resolved += 1;
        options.insert(
            id,
            (
                provider,
                ProdOption {
                    id,
                    identifier: c.string(o, "<Identifier>k__BackingField").unwrap_or_default(),
                    status: c.int(o, "<Status>k__BackingField").unwrap_or(-1),
                    locked_reason: c.int(o, "<LockedReason>k__BackingField").unwrap_or(-1),
                    limited: c.int(o, "<IsLimitedUnit>k__BackingField").unwrap_or(0) != 0,
                    spawns_building: c.int(o, "<SpawnsBuildingInsteadOfUnit>k__BackingField").unwrap_or(0) != 0,
                    cost: c.obj(o, "<BuildCosts>k__BackingField").map(|l| list_costs(sh, l)).unwrap_or_default(),
                    pop: c.int(o, "<PopulationCost>k__BackingField").unwrap_or(0),
                    paid_min: Vec::new(),
                },
            ),
        );
    }

    // Progress entries of our slot, by producer entity id.
    let gpool = c.obj(ps, "_productionProgress")?;
    let mut progress: HashMap<i64, Vec<ProdProgress>> = HashMap::new();
    for id in c.list_ints(c.obj(gpool, "_activeList")?)? {
        let Ok(p) = c.pool_get(gpool, id, None) else {
            snap.progress_total += 1;
            continue;
        };
        if c.int(p, "<BattleSlotId>k__BackingField") != Some(snap.slot) {
            continue;
        }
        snap.progress_total += 1;
        let oid = c.int(p, "<ProductionOptionId>k__BackingField").unwrap_or(-1);
        let peid = c.int(p, "<ProducerEntityId>k__BackingField").unwrap_or(-1);
        let unit = c.string(p, "<UnitIdentifier>k__BackingField").unwrap_or_default();
        match options.get(&oid) {
            Some((_, o)) if o.identifier == unit && producer_eids.contains_key(&peid) => snap.progress_matched += 1,
            Some((_, o)) => snap.progress_mismatch.push((unit.clone(), o.identifier.clone())),
            None => snap.progress_mismatch.push((unit.clone(), format!("option {oid} not found"))),
        }
        progress.entry(peid).or_default().push(ProdProgress {
            option_id: oid,
            unit,
            progress: c.int(p, "<ProductionProgress>k__BackingField").unwrap_or(-1),
            time: c.f32(p, "<MatureProductionTime>k__BackingField").unwrap_or(f32::NAN),
        });
    }

    // Our producers, named and phased by the BUILDINGS walker.
    let structures: HashMap<i64, (String, bool)> =
        crate::buildings::build_snapshot(sh, snap.slot).rows.into_iter().map(|r| (r.entity_id, (r.identifier, r.phase == 3))).collect();
    for (&pid, &(eid, p)) in &producers {
        if c.int(p, "_battleSlotId") != Some(snap.slot) {
            continue;
        }
        let (name, finished) = structures.get(&eid).cloned().unwrap_or_else(|| (format!("entity {eid}"), false));
        let mut opts: Vec<ProdOption> = options
            .values()
            .filter(|(prov, _)| *prov == pid)
            .map(|(_, o)| {
                let mut o = o.clone();
                o.paid_min = paid.get(&o.identifier).cloned().unwrap_or_default();
                o
            })
            .collect();
        opts.sort_by_key(|o| o.id & 0x7F_FFFF);
        snap.buildings.push(ProdBuilding {
            entity_id: eid,
            provider_id: pid,
            name,
            finished,
            slots: c.obj(p, "_productionSlots").ok().and_then(|l| c.list_refs(l).ok()).map(|v| v.len() as i64).unwrap_or(-1),
            available_slots: c.int(p, "_availableProductionSlots").unwrap_or(-1),
            options: opts,
            in_progress: progress.remove(&eid).unwrap_or_default(),
        });
    }
    snap.buildings.sort_by(|a, b| a.name.cmp(&b.name).then(a.entity_id.cmp(&b.entity_id)));
    if !snap.check_ok() {
        return Err(format!(
            "self-check failed: producers {}/{}, options {}/{}, progress {}/{}",
            snap.producers_matched, snap.producers_total, snap.options_resolved, snap.options_total, snap.progress_matched, snap.progress_total
        ));
    }
    Ok(())
}
