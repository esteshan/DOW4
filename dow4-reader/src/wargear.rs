//! WARGEAR page data (worker thread, read-only). The game has no data class called
//! wargear: "Wargear" is the input layer of the upgrade-option overview
//! (SelectedEntityContextMenuViewModel._inputWargearLayer), whose data is the upgrade system:
//!   Battle._upgradeSystem (KingArt.BattleLib.Upgrades.UpgradeSystem)
//!     ._entityIdToUpgrades  Dictionary<int entityId, EntityUpgradesId>
//!     ._entityUpgrades      TypedIndexedPool<EntityUpgradesId, EntityUpgrades>
//!         EntityUpgrades: <EntityId>, <BattleSlotId>, UpgradeSlots[] (EntityUpgradeSlot:
//!         <Id>, <SlotTag>, <SlotType>, SlotState, SlottedUpgrade, UpgradeOptions,
//!         _installedUpgradeIdentifier)
//!     ._upgradeOptions      Dictionary<BattleSlotId, pool<UpgradeOptionId, UpgradeOptionModel>>
//!         UpgradeOptionModel: <ModelId>, <Identifier>, <Status>
//!     ._entityIdToUpgradeProgressIds Dictionary<int, List<UpgradeProgressId>>
//!     ._upgradeProgress     pool<UpgradeProgressId, UpgradeProgressModel>
//!         <UpgradeIdentifier>, <UpgradeSlotId>, <UpgradeTime>, <Progress>
//!         (IncreaseProductionProgress clamps Progress to [0, UpgradeTime], so
//!         Progress / UpgradeTime is the fraction done)
//! Self-checks: record's own EntityId == dictionary key; on Installed slots the option
//! named by SlottedUpgrade == _installedUpgradeIdentifier; Upgrading slots have a
//! progress entry with that slot's Id.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::time::Instant;

use crate::dossier::{Ctx, battle_root};
use crate::index::{Kind, read_int};
use crate::player::dict_entries;
use crate::shared::Shared;
use crate::units::list_items;
use crate::mem;

/// UpgradeSlotState literal values (decoded with `enum`): 0 Free, 1 Upgrading, 2 Installed.
pub const SLOT_FREE: i64 = 0;
pub const SLOT_UPGRADING: i64 = 1;
pub const SLOT_INSTALLED: i64 = 2;

fn slot_state_name(v: i64) -> String {
    match v {
        SLOT_FREE => "free".into(),
        SLOT_UPGRADING => "upgrading".into(),
        SLOT_INSTALLED => "installed".into(),
        n => n.to_string(),
    }
}

/// ResourceType literal values (GAME_NOTES): 0 Requisition, 1 Power, 2 Population, 3 Waaagh, …
pub fn resource_short(t: i64) -> String {
    match t {
        0 => "req".into(),
        1 => "power".into(),
        2 => "pop".into(),
        3 => "waaagh".into(),
        4 => "research".into(),
        5 => "dominion".into(),
        6 => "cp".into(),
        7 => "vp".into(),
        n => format!("res{n}"),
    }
}

/// UpgradeOptionStatus literal values: 0 Visible, 1 Hidden, 2 Locked.
fn option_status_name(v: i64) -> &'static str {
    match v {
        0 => "visible",
        1 => "hidden",
        2 => "locked",
        _ => "?",
    }
}

#[derive(Clone, Debug, Default)]
pub struct OptionRow {
    /// UpgradeOptionModel.<ModelId> (the UpgradeOptionId StartUpgradeAction takes).
    pub id: i64,
    pub identifier: String,
    pub status: i64,
    /// Base cost from UpgradeOptionModel._data._upgradeCost: (ResourceType, Amount).
    /// The game's GetUpgradeCost also applies skirmish overrides and modifiers, so the
    /// amount actually paid can differ.
    pub cost: Vec<(i64, f32)>,
    /// The game's own condition check for this option on this entity
    /// (EntityUpgrades.UpgradeOptionIdToConditionId -> ConditionSystem._activeConditions ->
    /// ConditionsModel.IsValid, what UpgradeSystem.StartUpgrade tests). None = no condition found.
    pub conditions_ok: Option<bool>,
}

/// UpgradeSlotType literal values: 0 Single, 1 Double, 2 Loadout, 3 Immutable, 4 AttachBuff, 5 Managed.
pub fn slot_type_name(v: i64) -> &'static str {
    match v {
        0 => "Single",
        1 => "Double",
        2 => "Loadout",
        3 => "Immutable",
        4 => "AttachBuff",
        5 => "Managed",
        _ => "?",
    }
}

#[derive(Clone, Debug, Default)]
pub struct SlotRow {
    pub id: i64,
    pub tag: String,
    /// EntityUpgradeSlot.<SlotType>
    pub slot_type: i64,
    pub state: i64,
    pub installed: Option<String>,
    pub options: Vec<OptionRow>,
    /// (upgrade identifier, Progress, UpgradeTime) of the progress entry for this slot.
    pub progress: Option<(String, f32, f32)>,
    pub addr: usize,
}

#[derive(Clone, Debug, Default)]
pub struct WargearEntity {
    pub entity_id: i64,
    /// Unit or building identifier; empty if the entity is neither (shown as "entity N").
    pub name: String,
    pub is_building: bool,
    /// Unit.<SyncIsInReserve> (units only).
    pub in_reserve: bool,
    /// Commander (UnitRow.is_hero).
    pub is_hero: bool,
    pub slots: Vec<SlotRow>,
    pub addr: usize,
}

impl WargearEntity {
    pub fn installed_count(&self) -> usize {
        self.slots.iter().filter(|s| s.state == SLOT_INSTALLED).count()
    }
}

#[derive(Clone, Debug, Default)]
pub struct WargearSnapshot {
    pub error: String,
    pub tick: i64,
    pub slot: i64,
    /// Live entries of _entityIdToUpgrades (all slots) and how many resolved to a record
    /// whose own EntityId equals the key.
    pub records_total: usize,
    pub records_matched: usize,
    /// Installed slots whose SlottedUpgrade option name equals _installedUpgradeIdentifier.
    pub installed_ok: usize,
    pub installed_total: usize,
    /// Upgrading slots with a progress entry for that slot id.
    pub upgrading_ok: usize,
    pub upgrading_total: usize,
    /// Option ids resolved to names in _upgradeOptions[slot].
    pub options_resolved: usize,
    pub options_total: usize,
    pub entities: Vec<WargearEntity>,
    pub took_ms: u128,
}

impl WargearSnapshot {
    pub fn check_ok(&self) -> bool {
        self.records_total > 0
            && self.records_matched == self.records_total
            && self.installed_ok == self.installed_total
            && self.upgrading_ok == self.upgrading_total
    }

    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if !self.error.is_empty() {
            let _ = writeln!(s, "error: {}", self.error);
        }
        let _ = writeln!(
            s,
            "slot {}  entities {}  | self-check {} (records {}/{} own EntityId; installed {}/{} match; upgrading {}/{} have progress; option names {}/{}) | {} ms",
            self.slot,
            self.entities.len(),
            if self.check_ok() { "ok" } else { "FAILED" },
            self.records_matched,
            self.records_total,
            self.installed_ok,
            self.installed_total,
            self.upgrading_ok,
            self.upgrading_total,
            self.options_resolved,
            self.options_total,
            self.took_ms
        );
        for e in &self.entities {
            let _ = writeln!(
                s,
                "\n{} {}  entity {}  ({} slots, {} installed) @0x{:X}",
                if e.is_building { "BUILDING" } else { "UNIT    " },
                if e.name.is_empty() { "?" } else { &e.name },
                e.entity_id,
                e.slots.len(),
                e.installed_count(),
                e.addr
            );
            for sl in &e.slots {
                let what = match (&sl.installed, &sl.progress) {
                    (_, Some((id, p, t))) if *t > 0.0 => format!("{id} {:.0}% ({p:.1}/{t:.1})", p / t * 100.0),
                    (_, Some((id, p, t))) => format!("{id} ({p:.1}/{t:.1})"),
                    (Some(i), None) => i.clone(),
                    (None, None) => "-".into(),
                };
                let _ = writeln!(s, "  slot {} {:<16} {:<10} {:<10} {}", sl.id, sl.tag, slot_type_name(sl.slot_type), slot_state_name(sl.state), what);
                let opts: Vec<String> = sl
                    .options
                    .iter()
                    .map(|o| {
                        let cost: Vec<String> = o.cost.iter().map(|(t, a)| format!("{}:{a:.0}", resource_short(*t))).collect();
                        let status = format!(
                        "{}{}",
                        if o.status == 0 { String::new() } else { format!(" ({})", option_status_name(o.status)) },
                        match o.conditions_ok {
                            Some(false) => " (conditions not met)",
                            _ => "",
                        }
                    );
                        format!("#{} {}{status} [{}]", o.id, o.identifier, cost.join(" "))
                    })
                    .collect();
                if !opts.is_empty() {
                    let _ = writeln!(s, "      options: {}", opts.join(", "));
                }
            }
        }
        s
    }
}

pub fn build_snapshot(sh: &Shared, slot: i64) -> WargearSnapshot {
    let t = Instant::now();
    let mut snap = WargearSnapshot { slot, ..Default::default() };
    if let Err(e) = walk(sh, &mut snap) {
        snap.error = e;
    }
    snap.took_ms = t.elapsed().as_millis();
    snap
}

/// Integer key/value of a dictionary slot (int or enum).
fn kint(kind: Kind, a: usize) -> Option<i64> {
    match kind {
        Kind::Enum(sz, s, _) => read_int(a, sz, s),
        Kind::I4 => mem::read::<i32>(a).map(i64::from),
        Kind::I8 => mem::read::<i64>(a),
        _ => None,
    }
}

/// UpgradeOptionModel._data._upgradeCost (ResourceCost[] of {TypeOfResource, Amount}),
/// fields looked up by name on the element struct.
fn base_cost(c: &Ctx, api: &crate::il2cpp::Api, ix: &crate::index::Index, option: usize) -> Vec<(i64, f32)> {
    let Some(arr) = c.obj(option, "_data").ok().and_then(|d| c.obj(d, "_upgradeCost").ok()) else { return Vec::new() };
    let Some(k) = mem::read_ptr(arr) else { return Vec::new() };
    let (ek, stride) = unsafe {
        let ek = (api.class_get_element_class)(k as crate::il2cpp::P);
        (ek as usize, if ek.is_null() { 0 } else { (api.class_array_element_size)(ek) })
    };
    if stride <= 0 || stride > 64 {
        return Vec::new();
    }
    let Some(cls) = crate::player::class_full(c_sh(c), api, ix, ek) else { return Vec::new() };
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

fn c_sh<'a>(c: &Ctx<'a>) -> &'a Shared {
    c.shared()
}

fn walk(sh: &Shared, snap: &mut WargearSnapshot) -> Result<(), String> {
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else {
        return Err("index not ready".into());
    };
    let c = Ctx::new(sh, api, ix);
    let battle = battle_root(sh, api)?;
    snap.tick = c.int(battle, "_currentTick").unwrap_or(-1);
    let ups = c.obj(battle, "_upgradeSystem")?;

    // Option id -> (identifier, status) for our slot, by each model's own <ModelId>.
    let mut options: HashMap<i64, OptionRow> = HashMap::new();
    for (ka, kf, va, _) in dict_entries(sh, api, ix, c.obj(ups, "_upgradeOptions")?)? {
        if kint(kf.kind, ka) != Some(snap.slot) {
            continue;
        }
        let pool = mem::read_ptr(va).filter(|&p| p != 0).ok_or("upgrade option pool null")?;
        let (_, items) = list_items(sh, api, ix, c.obj(pool, "_entries")?)?;
        for o in items.into_iter().filter_map(mem::read_ptr).filter(|&p| p != 0) {
            if let Some(id) = c.int(o, "<ModelId>k__BackingField") {
                options.insert(
                    id,
                    OptionRow {
                        id,
                        identifier: c.string(o, "<Identifier>k__BackingField").unwrap_or_default(),
                        status: c.int(o, "<Status>k__BackingField").unwrap_or(-1),
                        cost: base_cost(&c, api, ix, o),
                        conditions_ok: None,
                    },
                );
            }
        }
    }

    // Progress entries by entity id.
    let mut progress: HashMap<i64, Vec<(i64, String, f32, f32)>> = HashMap::new();
    if let (Ok(pd), Ok(ppool)) = (c.obj(ups, "_entityIdToUpgradeProgressIds"), c.obj(ups, "_upgradeProgress")) {
        for (ka, kf, va, _) in dict_entries(sh, api, ix, pd).unwrap_or_default() {
            let Some(eid) = kint(kf.kind, ka) else { continue };
            let Some(list) = mem::read_ptr(va).filter(|&p| p != 0) else { continue };
            for id in c.list_ints(list).unwrap_or_default() {
                let Ok(p) = c.pool_get(ppool, id, Some("<UpgradeProgressModelId>k__BackingField")) else { continue };
                if c.int(p, "<UpgradingEntityId>k__BackingField").is_some_and(|e| e != eid) {
                    continue;
                }
                progress.entry(eid).or_default().push((
                    c.int(p, "<UpgradeSlotId>k__BackingField").unwrap_or(-1),
                    c.string(p, "<UpgradeIdentifier>k__BackingField").unwrap_or_default(),
                    c.f32(p, "<Progress>k__BackingField").unwrap_or(f32::NAN),
                    c.f32(p, "<UpgradeTime>k__BackingField").unwrap_or(f32::NAN),
                ));
            }
        }
    }

    // Names: our units and buildings by entity id (same walkers as UNITS / BUILDINGS).
    let mut names: HashMap<i64, (String, bool, bool, bool)> = HashMap::new();
    for r in crate::units::build_snapshot(sh, snap.slot).rows {
        names.insert(r.entity_id, (r.identifier, false, r.in_reserve, r.is_hero));
    }
    for r in crate::buildings::build_snapshot(sh, snap.slot).rows {
        names.insert(r.entity_id, (r.identifier, true, false, false));
    }

    let pool = c.obj(ups, "_entityUpgrades")?;
    let cond_pool = c.obj(battle, "_conditionSystem").and_then(|cs| c.obj(cs, "_activeConditions")).ok();
    for (ka, kf, va, vf) in dict_entries(sh, api, ix, c.obj(ups, "_entityIdToUpgrades")?)? {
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
        let (name, is_building, in_reserve, is_hero) = names.get(&eid).cloned().unwrap_or_default();
        let mut ent = WargearEntity { entity_id: eid, name, is_building, in_reserve, is_hero, addr: rec, ..Default::default() };
        let prog = progress.get(&eid).cloned().unwrap_or_default();
        // Option id -> ConditionsModel.IsValid for this entity.
        let mut cond_ok: HashMap<i64, bool> = HashMap::new();
        if let (Ok(d), Some(cpool)) = (c.obj(rec, "UpgradeOptionIdToConditionId"), cond_pool) {
            for (ka2, kf2, va2, vf2) in dict_entries(sh, api, ix, d).unwrap_or_default() {
                let (Some(oid), Some(cid)) = (kint(kf2.kind, ka2), kint(vf2.kind, va2)) else { continue };
                if let Ok(cm) = c.pool_get(cpool, cid, Some("ModelId")) {
                    if let Some(v) = c.int(cm, "IsValid") {
                        cond_ok.insert(oid, v != 0);
                    }
                }
            }
        }
        if let Ok(arr) = c.obj(rec, "UpgradeSlots") {
            for s in c.array_refs(arr) {
                let sid = c.int(s, "<Id>k__BackingField").unwrap_or(-1);
                let state = c.int(s, "SlotState").unwrap_or(-1);
                let installed = c.string(s, "_installedUpgradeIdentifier").filter(|x| !x.is_empty());
                let mut opts = Vec::new();
                if let Ok(l) = c.obj(s, "UpgradeOptions") {
                    for oid in c.list_ints(l).unwrap_or_default() {
                        snap.options_total += 1;
                        match options.get(&oid) {
                            Some(o) => {
                                snap.options_resolved += 1;
                                opts.push(o.clone());
                            }
                            None => opts.push(OptionRow { id: oid, identifier: format!("option {oid}"), status: -1, cost: Vec::new(), conditions_ok: None }),
                        }
                        if let Some(last) = opts.last_mut() {
                            last.conditions_ok = cond_ok.get(&oid).copied();
                        }
                    }
                }
                if state == SLOT_INSTALLED {
                    snap.installed_total += 1;
                    let slotted = c.int(s, "SlottedUpgrade").and_then(|o| options.get(&o)).map(|o| o.identifier.clone());
                    if slotted.is_some() && slotted == installed {
                        snap.installed_ok += 1;
                    }
                }
                let p = prog.iter().find(|(ps, ..)| *ps == sid).map(|(_, n, p, t)| (n.clone(), *p, *t));
                if state == SLOT_UPGRADING {
                    snap.upgrading_total += 1;
                    if p.is_some() {
                        snap.upgrading_ok += 1;
                    }
                }
                ent.slots.push(SlotRow {
                    id: sid,
                    tag: c.string(s, "<SlotTag>k__BackingField").unwrap_or_default(),
                    slot_type: c.int(s, "<SlotType>k__BackingField").unwrap_or(-1),
                    state,
                    installed,
                    options: opts,
                    progress: p,
                    addr: s,
                });
            }
        }
        snap.entities.push(ent);
    }
    // Units first, then buildings, then anything unnamed; by name within each.
    snap.entities.sort_by(|a, b| {
        let rank = |e: &WargearEntity| if e.name.is_empty() { 2 } else if e.is_building { 1 } else { 0 };
        rank(a).cmp(&rank(b)).then(a.name.cmp(&b.name)).then(a.entity_id.cmp(&b.entity_id))
    });
    if snap.records_matched != snap.records_total {
        return Err(format!("self-check failed: {} of {} upgrade records matched their own EntityId", snap.records_matched, snap.records_total));
    }
    Ok(())
}
