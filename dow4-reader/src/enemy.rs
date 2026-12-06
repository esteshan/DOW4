//! ENEMY page data (worker thread, read-only). Enemy slots are found the way the game's
//! BattleParticipantSystem.IsEnemy (RVA 0x315FCF0) decides it:
//!   Battle._battleParticipantSystem
//!     ._relationships  Bidirectional2DArray<BattleSlotId, RelationshipFlags>
//!         array (RelationshipFlags[,]), _xOffset, _yOffset
//!         value = array[(own + _xOffset) * len1 + (other + _yOffset)]   (RVA 0x1BCF670)
//!     IsEnemy(own, other) == (value == EnemyFlags (8))
//!     .BattleSlots     BidirectionalList<BattleSlotId, BattleSlot> (List + _offset)
//!         BattleSlot: <Id>, <Faction>, <TeamId>, <SubFactionId>, <RegisteredOperators>
//! Each enemy slot's units and buildings come from the same per-slot walkers as the
//! UNITS and BUILDINGS pages; resources from the PLAYER page's reader.
//! Self-checks: relationship[own, own] == SelfFlags (7); every BattleSlots entry's own
//! <Id> == list index - _offset.
//!
//! The snapshot includes data behind fog of war.

use std::fmt::Write as _;
use std::time::Instant;

use crate::buildings::BuildingRow;
use crate::il2cpp::{Api, P};
use crate::index::{Index, static_base};
use crate::player::{PlayerSnapshot, ResourceRow, class_full, int_field, obj_field, read_resources, text_field};
use crate::shared::Shared;
use crate::units::{UnitRow, list_items};
use crate::mem;

const ENEMY_FLAGS: i64 = 8;
const SELF_FLAGS: i64 = 7;

#[derive(Clone, Debug, Default)]
pub struct EnemyPlayer {
    pub slot: i64,
    /// Operator name; empty for a slot without an operator (e.g. a scenario faction).
    pub name: String,
    pub ai: bool,
    pub has_operator: bool,
    pub faction: String,
    pub sub_faction: String,
    pub team: String,
    pub resources: Vec<ResourceRow>,
    pub units: Vec<UnitRow>,
    pub buildings: Vec<BuildingRow>,
    /// Per-player problems (missing resources entry, a walker's self-check), not page errors.
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct EnemySnapshot {
    pub error: String,
    pub tick: i64,
    pub own_slot: i64,
    /// relationship[own, own] (expected SelfFlags = 7).
    pub self_relation: i64,
    /// Every BattleSlots entry's own <Id> matched its list position.
    pub slots_check: bool,
    pub slot_count: usize,
    /// Every slot: (id, faction, relationship[own, id]).
    pub relations: Vec<(i64, String, i64)>,
    pub players: Vec<EnemyPlayer>,
    pub took_ms: u128,
}

impl EnemySnapshot {
    pub fn check_ok(&self) -> bool {
        self.self_relation == SELF_FLAGS && self.slots_check
    }

    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if !self.error.is_empty() {
            let _ = writeln!(s, "error: {}", self.error);
        }
        // A refused snapshot (battle check, index) walks no slots: the check did not run, and
        // its fields still hold their defaults, so don't print them as results.
        if !self.check_ok() && !self.error.is_empty() && self.slot_count == 0 && !self.error.starts_with("self-check") {
            let _ = writeln!(s, "own slot {}  enemies 0  | self-check not run (snapshot refused) | {} ms", self.own_slot, self.took_ms);
            return s;
        }
        let _ = writeln!(
            s,
            "own slot {}  enemies {}  | self-check {} (relationship[own,own] = {} expected {}; slot ids {} over {} slots) | {} ms",
            self.own_slot,
            self.players.len(),
            if self.check_ok() { "ok" } else { "FAILED" },
            self.self_relation,
            SELF_FLAGS,
            if self.slots_check { "ok" } else { "MISMATCH" },
            self.slot_count,
            self.took_ms
        );
        let rel: Vec<String> = self.relations.iter().map(|(id, f, r)| format!("{id} {f}={r}")).collect();
        let _ = writeln!(s, "relationship[own, slot] (8 = EnemyFlags): {}", rel.join(", "));
        for p in &self.players {
            let _ = writeln!(
                s,
                "\nslot {}  {}  {}  {} / {}  team {}",
                p.slot,
                if p.has_operator { p.name.as_str() } else { "(no operator)" },
                if !p.has_operator { "" } else if p.ai { "AI" } else { "HUMAN" },
                p.faction,
                p.sub_faction,
                p.team
            );
            for n in &p.notes {
                let _ = writeln!(s, "  note: {n}");
            }
            let res: Vec<String> = p
                .resources
                .iter()
                .map(|r| {
                    let v = if r.limit > 0.0 { format!("{} {:.0}/{:.0}", r.name, r.balance, r.limit) } else { format!("{} {:.0}", r.name, r.balance) };
                    if r.ignored { format!("{v} (ignored)") } else { v }
                })
                .collect();
            let _ = writeln!(s, "  resources: {}", res.join(", "));
            let _ = writeln!(s, "  units {}", p.units.len());
            for u in &p.units {
                let _ = writeln!(
                    s,
                    "    {:<40} hp {:>5} models {:>2} pos ({:>7.1},{:>7.1}) {}",
                    u.identifier,
                    u.health.map(|(c, m)| format!("{:.0}%", c / m * 100.0)).unwrap_or_else(|| "-".into()),
                    u.members,
                    u.x,
                    u.y,
                    if u.retreating { "RETREATING" } else if u.attached_to >= 0 { "attached" } else if u.in_reserve { "reserve" } else { "field" }
                );
            }
            let _ = writeln!(s, "  buildings {}", p.buildings.len());
            for b in &p.buildings {
                let _ = writeln!(
                    s,
                    "    {:<40} hp {:>6} {:<18} pos ({:>7.1},{:>7.1})",
                    b.identifier,
                    if b.invulnerable { "invuln".into() } else { b.health.map(|(c, m)| format!("{:.0}%", c / m * 100.0)).unwrap_or_else(|| "-".into()) },
                    b.phase_name,
                    b.x,
                    b.y
                );
            }
        }
        s
    }
}

/// relationship[a, b] from a Bidirectional2DArray<BattleSlotId, RelationshipFlags>,
/// indexed as the game's getter does, with both indices bounds-checked.
fn relationship(sh: &Shared, api: &Api, ix: &Index, rel: usize, a: i64, b: i64) -> Option<i64> {
    let arr = obj_field(sh, api, ix, rel, "array").ok()?;
    let xo = int_field(sh, api, ix, rel, "_xOffset")?;
    let yo = int_field(sh, api, ix, rel, "_yOffset")?;
    // Multi-dimensional Il2CppArray: bounds* at +0x10 (Il2CppArrayBounds {length: usize, lower_bound: i32}).
    let bounds = mem::read_ptr(arr + 0x10).filter(|&p| p != 0)?;
    let len0 = mem::read::<usize>(bounds)? as i64;
    let len1 = mem::read::<usize>(bounds + 16)? as i64;
    let (i, j) = (a + xo, b + yo);
    if !(0..len0).contains(&i) || !(0..len1).contains(&j) || len0 * len1 > 4096 {
        return None;
    }
    let k = mem::read_ptr(arr)?;
    let stride = unsafe {
        let ek = (api.class_get_element_class)(k as P);
        if ek.is_null() { 0 } else { (api.class_array_element_size)(ek) }
    };
    if stride != 4 {
        return None;
    }
    mem::read::<i32>(arr + ix.layout.array_header + ((i * len1 + j) as usize) * 4).map(i64::from)
}

pub fn build_snapshot(sh: &Shared, own_slot: i64) -> EnemySnapshot {
    let t = Instant::now();
    let mut snap = EnemySnapshot { own_slot, ..Default::default() };
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else {
        snap.error = "index not ready".into();
        return snap;
    };
    if let Err(e) = walk(sh, api, ix, &mut snap) {
        snap.error = e;
    }
    snap.took_ms = t.elapsed().as_millis();
    snap
}

fn walk(sh: &Shared, api: &Api, ix: &Index, snap: &mut EnemySnapshot) -> Result<(), String> {
    let battle_cls = sh.find_class("KingArt.BattleLib.Battle").ok_or("Battle class not found")?;
    let inst = battle_cls.fields.iter().find(|f| f.is_static && f.name == "Instance").ok_or("Battle.Instance missing")?;
    let sb = static_base(api, battle_cls.ptr);
    let battle = if sb == 0 { 0 } else { mem::read_ptr(sb.wrapping_add(inst.offset)).unwrap_or(0) };
    if battle == 0 {
        return Err("no battle in progress".into());
    }
    snap.tick = int_field(sh, api, ix, battle, "_currentTick").unwrap_or(-1);
    let class_name = |o: usize| mem::read_ptr(o).and_then(|k| class_full(sh, api, ix, k)).map(|c| c.full_name.clone()).unwrap_or_default();

    let bps = obj_field(sh, api, ix, battle, "_battleParticipantSystem")?;
    obj_field(sh, api, ix, bps, "<LocalOperator>k__BackingField")?;

    let rel = obj_field(sh, api, ix, bps, "_relationships")?;
    snap.self_relation = relationship(sh, api, ix, rel, snap.own_slot, snap.own_slot).unwrap_or(-1);
    if snap.self_relation != SELF_FLAGS {
        return Err(format!("self-check failed: relationship[own,own] = {} (expected {SELF_FLAGS})", snap.self_relation));
    }

    let slots = obj_field(sh, api, ix, bps, "BattleSlots")?;
    let offset = int_field(sh, api, ix, slots, "_offset").ok_or("BattleSlots._offset unreadable")?;
    let (_, entries) = list_items(sh, api, ix, slots)?;
    snap.slot_count = entries.len();
    snap.slots_check = true;
    let mut enemy_slots = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let Some(bs) = mem::read_ptr(*e).filter(|&p| p != 0) else { continue };
        let Some(id) = int_field(sh, api, ix, bs, "<Id>k__BackingField") else { continue };
        if id != i as i64 - offset {
            snap.slots_check = false;
        }
        let r = relationship(sh, api, ix, rel, snap.own_slot, id);
        snap.relations.push((id, text_field(sh, api, ix, bs, "<Faction>k__BackingField"), r.unwrap_or(-1)));
        if id != snap.own_slot && r == Some(ENEMY_FLAGS) {
            enemy_slots.push((id, bs));
        }
    }
    if !snap.slots_check {
        return Err("self-check failed: a BattleSlots entry's <Id> does not match its list position".into());
    }

    for (id, bs) in enemy_slots {
        let mut p = EnemyPlayer {
            slot: id,
            faction: text_field(sh, api, ix, bs, "<Faction>k__BackingField"),
            sub_faction: text_field(sh, api, ix, bs, "<SubFactionId>k__BackingField"),
            team: text_field(sh, api, ix, bs, "<TeamId>k__BackingField"),
            ..Default::default()
        };
        // First registered operator, if any.
        if let Some(op) = obj_field(sh, api, ix, bs, "<RegisteredOperators>k__BackingField")
            .ok()
            .and_then(|l| list_items(sh, api, ix, l).ok())
            .and_then(|(_, items)| items.first().and_then(|&a| mem::read_ptr(a)).filter(|&p| p != 0))
        {
            p.has_operator = true;
            p.name = text_field(sh, api, ix, op, "<PlayerName>k__BackingField");
            p.ai = class_name(op).contains("AIOperator");
        }
        let mut tmp = PlayerSnapshot::default();
        match read_resources(sh, api, ix, battle, id, &mut tmp) {
            Ok(()) => p.resources = tmp.resources,
            Err(e) => p.notes.push(format!("resources: {e}")),
        }
        let u = crate::units::build_snapshot(sh, id);
        if !u.error.is_empty() {
            p.notes.push(format!("units: {}", u.error));
        }
        p.units = u.rows;
        let b = crate::buildings::build_snapshot(sh, id);
        if !b.error.is_empty() {
            p.notes.push(format!("buildings: {}", b.error));
        }
        p.buildings = b.rows;
        snap.players.push(p);
    }
    Ok(())
}
