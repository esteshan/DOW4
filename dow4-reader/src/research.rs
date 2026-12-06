//! Research data for BUILDINGS > AUTO (worker thread, read-only).
//!   Battle._researchSystem (KingArt.BattleLib.Research.ResearchSystem)
//!     ._entityIdToResearchId   Dictionary<int entityId, EntityResearchId>
//!     ._entityResearch         pool<EntityResearchId, EntityResearch>
//!         EntityResearch: <EntityId>, <BattleSlotId>, <ResearchOptions> List<EntityResearchOption
//!         {<Id> ResearchOptionId, <ConditionsModelId>}> (inline structs)
//!     ._researchOptions        Dictionary<BattleSlotId, pool<ResearchOptionId, ResearchOptionModel>>
//!         ResearchOptionModel: <ModelId>, <Status> (0 Visible, 1 Hidden, 2 Locked), <Identifier>,
//!         <Duration>, _data (ResearchSimulationData: Cost ResourceCost[], DependsOnResearch)
//!     ._battleSlotResearch     Dictionary<BattleSlotId, BattleSlotResearch{FinishedResearchIdentifiers}>
//!     .EntityIdToResearchProgressIds Dictionary<int, List<ResearchProgressId>>
//!     ._researchProgress       pool<ResearchProgressId, ResearchProgressModel>
//!         <Id>, <Identifier>, <ResearchTime>, <Progress>, <ResearchingEntityId>
//! Self-checks: record's own EntityId == dictionary key; every option id resolves to a name;
//! every progress entry's ResearchingEntityId == its dictionary key.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use crate::dossier::{Ctx, battle_root};
use crate::index::{Kind, read_int};
use crate::player::{class_full, dict_entries};
use crate::shared::Shared;
use crate::units::list_items;
use crate::wargear::resource_short;
use crate::mem;

#[derive(Clone, Debug, Default)]
pub struct ResearchOpt {
    pub id: i64,
    pub identifier: String,
    /// 0 Visible, 1 Hidden, 2 Locked
    pub status: i64,
    pub duration: i64,
    /// Base cost from _data.Cost: (ResourceType, Amount).
    pub cost: Vec<(i64, f32)>,
    pub depends_on: String,
    pub researched: bool,
    /// Being researched by any of our buildings.
    pub researching: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ResearchBuilding {
    pub entity_id: i64,
    pub name: String,
    /// Structure phase 3 (FinishedStructure).
    pub finished: bool,
    /// (identifier, Progress, ResearchTime) of this building's progress entries.
    pub in_progress: Vec<(String, f32, f32)>,
    pub options: Vec<ResearchOpt>,
    pub addr: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ResearchSnapshot {
    pub error: String,
    pub tick: i64,
    pub slot: i64,
    pub records_total: usize,
    pub records_matched: usize,
    pub options_total: usize,
    pub options_resolved: usize,
    pub progress_total: usize,
    pub progress_matched: usize,
    pub finished: Vec<String>,
    pub buildings: Vec<ResearchBuilding>,
}

impl ResearchSnapshot {
    pub fn check_ok(&self) -> bool {
        self.records_matched == self.records_total && self.options_resolved == self.options_total && self.progress_matched == self.progress_total
    }

    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if !self.error.is_empty() {
            let _ = writeln!(s, "error: {}", self.error);
        }
        let _ = writeln!(
            s,
            "slot {}  research buildings {}  researched {} | self-check {} (records {}/{} own EntityId; option names {}/{}; progress {}/{} own entity)",
            self.slot,
            self.buildings.len(),
            self.finished.len(),
            if self.check_ok() { "ok" } else { "FAILED" },
            self.records_matched,
            self.records_total,
            self.options_resolved,
            self.options_total,
            self.progress_matched,
            self.progress_total
        );
        if !self.finished.is_empty() {
            let _ = writeln!(s, "researched: {}", self.finished.join(", "));
        }
        for b in &self.buildings {
            let _ = writeln!(s, "\n{}  entity {}{} @0x{:X}", b.name, b.entity_id, if b.finished { "" } else { "  (not finished)" }, b.addr);
            for (id, p, t) in &b.in_progress {
                let _ = writeln!(s, "  researching {id} {p:.1}/{t:.1}");
            }
            for o in &b.options {
                let cost: Vec<String> = o.cost.iter().map(|(t, a)| format!("{}:{a:.0}", resource_short(*t))).collect();
                let status = match o.status {
                    0 => "visible",
                    1 => "hidden",
                    2 => "locked",
                    _ => "?",
                };
                let _ = writeln!(
                    s,
                    "  #{:<4} {:<46} {:<8} {:>4}s [{}]{}{}{}",
                    o.id,
                    o.identifier,
                    status,
                    o.duration,
                    cost.join(" "),
                    if o.depends_on.is_empty() { String::new() } else { format!(" needs {}", o.depends_on) },
                    if o.researched { " RESEARCHED" } else { "" },
                    if o.researching { " RESEARCHING" } else { "" }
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

/// ResourceCost[] (TypeOfResource, Amount) by field name.
fn costs(c: &Ctx, sh: &Shared, arr: usize) -> Vec<(i64, f32)> {
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return Vec::new() };
    let Some(k) = mem::read_ptr(arr) else { return Vec::new() };
    let (ek, stride) = unsafe {
        let ek = (api.class_get_element_class)(k as crate::il2cpp::P);
        (ek as usize, if ek.is_null() { 0 } else { (api.class_array_element_size)(ek) })
    };
    if stride <= 0 || stride > 64 {
        return Vec::new();
    }
    let _ = c;
    let Some(cls) = class_full(sh, api, ix, ek) else { return Vec::new() };
    let hdr = ix.layout.object_header;
    let off = |n: &str| cls.fields.iter().find(|f| !f.is_static && f.name == n).map(|f| (f.offset - hdr, f.kind));
    let (Some((t_off, t_kind)), Some((a_off, _))) = (off("TypeOfResource"), off("Amount")) else { return Vec::new() };
    let len = mem::read::<usize>(arr + ix.layout.array_length_offset).unwrap_or(0).min(16);
    (0..len)
        .filter_map(|i| {
            let e = arr + ix.layout.array_header + i * stride as usize;
            Some((kint(t_kind, e + t_off)?, mem::read::<f32>(e + a_off).filter(|v| v.is_finite())?))
        })
        .collect()
}

pub fn build_snapshot(sh: &Shared, slot: i64) -> ResearchSnapshot {
    let mut snap = ResearchSnapshot { slot, ..Default::default() };
    if let Err(e) = walk(sh, &mut snap) {
        snap.error = e;
    }
    snap
}

fn walk(sh: &Shared, snap: &mut ResearchSnapshot) -> Result<(), String> {
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else {
        return Err("index not ready".into());
    };
    let c = Ctx::new(sh, api, ix);
    let battle = battle_root(sh, api)?;
    snap.tick = c.int(battle, "_currentTick").unwrap_or(-1);
    let rs = c.obj(battle, "_researchSystem")?;
    let hdr = ix.layout.object_header;

    // Researched identifiers for our slot.
    let mut finished: HashSet<String> = HashSet::new();
    for (ka, kf, va, _) in dict_entries(sh, api, ix, c.obj(rs, "_battleSlotResearch")?)? {
        if kint(kf.kind, ka) != Some(snap.slot) {
            continue;
        }
        let Some(bsr) = mem::read_ptr(va).filter(|&p| p != 0) else { continue };
        if let Ok(l) = c.obj(bsr, "FinishedResearchIdentifiers") {
            for a in list_items(sh, api, ix, l).map(|x| x.1).unwrap_or_default() {
                if let Some(s) = mem::read_ptr(a).filter(|&p| p != 0).and_then(|p| mem::read_il2cpp_string(p, hdr, 128)) {
                    finished.insert(s);
                }
            }
        }
    }
    snap.finished = finished.iter().cloned().collect();
    snap.finished.sort();

    // Option models for our slot, by own <ModelId>.
    let mut models: HashMap<i64, ResearchOpt> = HashMap::new();
    for (ka, kf, va, _) in dict_entries(sh, api, ix, c.obj(rs, "_researchOptions")?)? {
        if kint(kf.kind, ka) != Some(snap.slot) {
            continue;
        }
        let pool = mem::read_ptr(va).filter(|&p| p != 0).ok_or("research option pool null")?;
        let (_, items) = list_items(sh, api, ix, c.obj(pool, "_entries")?)?;
        for o in items.into_iter().filter_map(mem::read_ptr).filter(|&p| p != 0) {
            let Some(id) = c.int(o, "<ModelId>k__BackingField") else { continue };
            let data = c.obj(o, "_data").ok();
            let identifier = c.string(o, "<Identifier>k__BackingField").unwrap_or_default();
            models.insert(
                id,
                ResearchOpt {
                    id,
                    researched: finished.contains(&identifier),
                    identifier,
                    status: c.int(o, "<Status>k__BackingField").unwrap_or(-1),
                    duration: c.int(o, "<Duration>k__BackingField").unwrap_or(-1),
                    cost: data.and_then(|d| c.obj(d, "Cost").ok()).map(|a| costs(&c, sh, a)).unwrap_or_default(),
                    depends_on: data.and_then(|d| c.string(d, "DependsOnResearch")).unwrap_or_default(),
                    researching: false,
                },
            );
        }
    }

    // Progress entries by entity.
    let mut progress: HashMap<i64, Vec<(String, f32, f32)>> = HashMap::new();
    if let (Ok(pd), Ok(ppool)) = (c.obj(rs, "EntityIdToResearchProgressIds"), c.obj(rs, "_researchProgress")) {
        for (ka, kf, va, _) in dict_entries(sh, api, ix, pd).unwrap_or_default() {
            let Some(eid) = kint(kf.kind, ka) else { continue };
            let Some(list) = mem::read_ptr(va).filter(|&p| p != 0) else { continue };
            for id in c.list_ints(list).unwrap_or_default() {
                snap.progress_total += 1;
                let Ok(p) = c.pool_get(ppool, id, Some("<Id>k__BackingField")) else { continue };
                if c.int(p, "<ResearchingEntityId>k__BackingField") != Some(eid) {
                    continue;
                }
                snap.progress_matched += 1;
                progress.entry(eid).or_default().push((
                    c.string(p, "<Identifier>k__BackingField").unwrap_or_default(),
                    c.f32(p, "<Progress>k__BackingField").unwrap_or(f32::NAN),
                    c.f32(p, "<ResearchTime>k__BackingField").unwrap_or(f32::NAN),
                ));
            }
        }
    }

    // Our buildings: names and phase from the BUILDINGS walker.
    let buildings: HashMap<i64, (String, bool)> =
        crate::buildings::build_snapshot(sh, snap.slot).rows.into_iter().map(|r| (r.entity_id, (r.identifier, r.phase == 3))).collect();

    let pool = c.obj(rs, "_entityResearch")?;
    for (ka, kf, va, vf) in dict_entries(sh, api, ix, c.obj(rs, "_entityIdToResearchId")?)? {
        let (Some(eid), Some(id)) = (kint(kf.kind, ka), kint(vf.kind, va)) else { continue };
        snap.records_total += 1;
        let Ok(rec) = c.pool_get(pool, id, None) else { continue };
        if c.int(rec, "<EntityId>k__BackingField") != Some(eid) {
            continue;
        }
        snap.records_matched += 1;
        if c.int(rec, "<BattleSlotId>k__BackingField") != Some(snap.slot) {
            continue;
        }
        let Some((name, finished_phase)) = buildings.get(&eid).cloned() else { continue };
        let mut b = ResearchBuilding { entity_id: eid, name, finished: finished_phase, in_progress: progress.get(&eid).cloned().unwrap_or_default(), addr: rec, ..Default::default() };
        if let Ok(l) = c.obj(rec, "<ResearchOptions>k__BackingField") {
            if let Ok((ecls, slots)) = list_items(sh, api, ix, l) {
                // Inline structs: field offsets include the object header.
                let id_off = ecls.fields.iter().find(|f| !f.is_static && f.name == "<Id>k__BackingField").map(|f| (f.offset - hdr, f.kind));
                for a in slots {
                    let Some(oid) = id_off.and_then(|(o, k)| kint(k, a + o)) else { continue };
                    snap.options_total += 1;
                    match models.get(&oid) {
                        Some(m) => {
                            snap.options_resolved += 1;
                            b.options.push(m.clone());
                        }
                        None => b.options.push(ResearchOpt { id: oid, identifier: format!("option {oid}"), status: -1, ..Default::default() }),
                    }
                }
            }
        }
        snap.buildings.push(b);
    }
    // Researching anywhere (by identifier) across our buildings.
    let busy_ids: HashSet<String> = snap.buildings.iter().flat_map(|b| b.in_progress.iter().map(|x| x.0.clone())).collect();
    for b in snap.buildings.iter_mut() {
        for o in b.options.iter_mut() {
            o.researching = busy_ids.contains(&o.identifier);
        }
    }
    snap.buildings.sort_by(|a, b| a.name.cmp(&b.name).then(a.entity_id.cmp(&b.entity_id)));
    if !snap.check_ok() {
        return Err(format!(
            "self-check failed: records {}/{}, option names {}/{}, progress {}/{}",
            snap.records_matched, snap.records_total, snap.options_resolved, snap.options_total, snap.progress_matched, snap.progress_total
        ));
    }
    Ok(())
}
