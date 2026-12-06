//! PLAYER page data. Runs on the worker thread (the only thread that may call
//! IL2CPP). Everything is located by class/field *name* starting from the
//! `KingArt.BattleLib.Battle.Instance` static, so nothing here hard-codes
//! offsets, and object addresses are re-walked on every refresh (they move
//! between matches). Only class layouts are cached.
//!
//! Path:
//!   Battle.Instance
//!     ._currentTick
//!     ._battleParticipantSystem.<LocalOperator>  -> PlayerName, <AssignedSlot>
//!         BattleSlot: Id, Faction, TeamId, SubFactionId, SetArmyPainterSchemeId
//!     ._resourceSystem._resources  Dictionary<BattleSlotId, BattleSlotResources>
//!         [our slot]._resources    Dictionary<ResourceType, BattleSlotResource>
//!             Balance, Limit, Ignored

use std::fmt::Write as _;
use std::sync::Arc;

use crate::il2cpp::{Api, P};
use crate::index::{Class, Field, Index, Kind, describe_class, read_int, static_base};
use crate::shared::Shared;
use crate::worker::plausible_class;
use crate::{log, mem};

#[derive(Clone, Debug, Default)]
pub struct ResourceRow {
    pub name: String,
    pub balance: f32,
    pub limit: f32,
    pub ignored: bool,
}

#[derive(Clone, Debug, Default)]
pub struct PlayerSnapshot {
    /// Empty when the snapshot is valid; otherwise why it isn't.
    pub error: String,
    pub tick: i32,
    pub name: String,
    pub slot: i64,
    pub team: String,
    pub faction: String,
    pub sub_faction: String,
    pub scheme: String,
    pub resources: Vec<ResourceRow>,
    /// Sanity check: BattleSlotResources.<BattleSlotId> matched its dictionary key.
    pub slot_check: bool,
    pub battle: usize,
    pub operator: usize,
    pub slot_obj: usize,
}

impl PlayerSnapshot {
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if !self.error.is_empty() {
            let _ = writeln!(s, "error: {}", self.error);
        }
        let _ = writeln!(s, "battle      0x{:X}  tick {}", self.battle, self.tick);
        let _ = writeln!(s, "player      {}  (operator 0x{:X})", self.name, self.operator);
        let _ = writeln!(s, "slot        {}  (0x{:X})", self.slot, self.slot_obj);
        let _ = writeln!(s, "team        {}", self.team);
        let _ = writeln!(s, "faction     {}", self.faction);
        let _ = writeln!(s, "subfaction  {}", if self.sub_faction.is_empty() { "none chosen (SubFactionId null)" } else { &self.sub_faction });
        let _ = writeln!(s, "scheme      {}", self.scheme);
        let _ = writeln!(s, "slot check  {}", if self.slot_check { "ok (dictionary key == BattleSlotResources.BattleSlotId)" } else { "FAILED / not run" });
        let _ = writeln!(s, "resources   (raw Balance / Limit / Ignored)");
        for r in &self.resources {
            // Population Balance is FREE capacity; the page shows used / limit.
            let used = if r.name.eq_ignore_ascii_case("Population") && r.limit > 0.0 && r.balance.is_finite() {
                format!("  ({:.0} used)", (r.limit - r.balance).max(0.0))
            } else {
                String::new()
            };
            let _ = writeln!(s, "  {:<16} {:>12.2} / {:>10.2}{}{}", r.name, r.balance, r.limit, if r.ignored { "  ignored" } else { "" }, used);
        }
        s
    }
}

/// Resolve a class pointer to its description on the worker, including all
/// parents (so field lookup by name sees inherited fields).
pub fn class_full(sh: &Shared, api: &Api, ix: &Index, k: usize) -> Option<Arc<Class>> {
    let mut first = None;
    let mut cur = k;
    for _ in 0..32 {
        if cur == 0 {
            break;
        }
        let c = match sh.class(cur) {
            Some(c) => c,
            None => {
                if !plausible_class(ix, cur) {
                    return None;
                }
                let c = Arc::new(describe_class(api, cur as P, ix.ga_base, ix.ga_size));
                sh.extra.lock().ok()?.insert(cur, c.clone());
                c
            }
        };
        if first.is_none() {
            first = Some(c.clone());
        }
        cur = c.parent;
    }
    first
}

/// Instance field of `obj` by name (searching the class and its parents).
pub fn field(sh: &Shared, api: &Api, ix: &Index, obj: usize, name: &str) -> Result<(usize, Field), String> {
    let k = mem::read_ptr(obj).ok_or_else(|| format!("0x{obj:X} unreadable (looking for {name})"))?;
    let cls = class_full(sh, api, ix, k).ok_or_else(|| format!("class 0x{k:X} unresolved (looking for {name})"))?;
    sh.instance_fields(&cls)
        .into_iter()
        .map(|(_, f)| f)
        .find(|f| f.name == name)
        .map(|f| (obj.wrapping_add(f.offset), f))
        .ok_or_else(|| format!("field {name} missing on {}", cls.full_name))
}

pub fn obj_field(sh: &Shared, api: &Api, ix: &Index, obj: usize, name: &str) -> Result<usize, String> {
    let (a, _) = field(sh, api, ix, obj, name)?;
    match mem::read_ptr(a) {
        Some(0) => Err(format!("{name} is null")),
        Some(p) => Ok(p),
        None => Err(format!("{name} unreadable")),
    }
}

pub(crate) fn text_field(sh: &Shared, api: &Api, ix: &Index, obj: usize, name: &str) -> String {
    match field(sh, api, ix, obj, name) {
        Ok((a, f)) => match f.kind {
            Kind::Str => mem::read_ptr(a)
                .filter(|&p| p != 0)
                .and_then(|p| mem::read_il2cpp_string(p, ix.layout.object_header, 128))
                .unwrap_or_default(),
            k => enum_text(sh, api, k, a),
        },
        Err(e) => format!("? ({e})"),
    }
}

pub fn int_field(sh: &Shared, api: &Api, ix: &Index, obj: usize, name: &str) -> Option<i64> {
    let (a, f) = field(sh, api, ix, obj, name).ok()?;
    match f.kind {
        Kind::Enum(sz, signed, _) => read_int(a, sz, signed),
        Kind::I4 => mem::read::<i32>(a).map(i64::from),
        Kind::U4 => mem::read::<u32>(a).map(i64::from),
        Kind::I8 => mem::read::<i64>(a),
        Kind::Bool | Kind::U1 => mem::read::<u8>(a).map(i64::from),
        Kind::I1 => mem::read::<i8>(a).map(i64::from),
        Kind::I2 => mem::read::<i16>(a).map(i64::from),
        Kind::U2 | Kind::Char => mem::read::<u16>(a).map(i64::from),
        _ => None,
    }
}

/// Decode an enum value as "Name" (falls back to the number, e.g. for flags).
fn enum_text(sh: &Shared, api: &Api, kind: Kind, addr: usize) -> String {
    match kind {
        Kind::Enum(sz, signed, k) => match read_int(addr, sz, signed) {
            Some(v) => ensure_enum(sh, api, k)
                .iter()
                .find(|(x, _)| *x == v)
                .map(|(_, n)| n.clone())
                .unwrap_or_else(|| v.to_string()),
            None => "??".into(),
        },
        _ => sh.fmt(kind, addr),
    }
}

/// Literal (const) values of an enum class, fetched once and cached.
/// `il2cpp_field_static_get_value` reads a literal's default value from metadata;
/// only called for classes that really are enums, on the attached worker thread.
pub fn ensure_enum(sh: &Shared, api: &Api, k: usize) -> Arc<Vec<(i64, String)>> {
    if let Some(v) = sh.enum_names.lock().ok().and_then(|m| m.get(&k).cloned()) {
        return v;
    }
    let mut out = Vec::new();
    let cls = sh.class(k).or_else(|| {
        let ix = sh.index.get()?;
        if !plausible_class(ix, k) {
            return None;
        }
        Some(Arc::new(describe_class(api, k as P, ix.ga_base, ix.ga_size)))
    });
    if let Some(cls) = cls.filter(|c| c.is_enum) {
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| log!("decoding enum literals (first: {})", cls.full_name));
        // Underlying type from the instance field `value__`.
        let base = cls.fields.iter().find(|f| !f.is_static).map(|f| f.kind);
        let (sz, signed) = match base {
            Some(Kind::I1) => (1, true),
            Some(Kind::U1) | Some(Kind::Bool) => (1, false),
            Some(Kind::I2) => (2, true),
            Some(Kind::U2) | Some(Kind::Char) => (2, false),
            Some(Kind::U4) => (4, false),
            Some(Kind::I8) => (8, true),
            Some(Kind::U8) => (8, false),
            _ => (4, true),
        };
        for f in cls.fields.iter().filter(|f| f.is_const && f.ptr != 0) {
            let mut buf = [0u8; 8];
            unsafe { (api.field_static_get_value)(f.ptr as P, buf.as_mut_ptr() as *mut std::ffi::c_void) };
            let v = match (sz, signed) {
                (1, true) => buf[0] as i8 as i64,
                (1, false) => buf[0] as i64,
                (2, true) => i16::from_le_bytes([buf[0], buf[1]]) as i64,
                (2, false) => u16::from_le_bytes([buf[0], buf[1]]) as i64,
                (4, true) => i32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as i64,
                (4, false) => u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as i64,
                _ => i64::from_le_bytes(buf),
            };
            out.push((v, f.name.clone()));
        }
    }
    let v = Arc::new(out);
    if let Ok(mut m) = sh.enum_names.lock() {
        m.insert(k, v.clone());
    }
    v
}

/// (key address, key field, value address, value field) for every live entry
/// of a System.Collections.Generic.Dictionary, using the runtime's own layout
/// for the inflated Entry<TKey,TValue> struct.
pub fn dict_entries(sh: &Shared, api: &Api, ix: &Index, dict: usize) -> Result<Vec<(usize, Field, usize, Field)>, String> {
    let entries = obj_field(sh, api, ix, dict, "_entries")?;
    let count = int_field(sh, api, ix, dict, "_count").ok_or("dictionary _count unreadable")?;
    let arr_k = mem::read_ptr(entries).ok_or("entries array unreadable")?;
    if !plausible_class(ix, arr_k) {
        return Err("entries array class implausible".into());
    }
    let (elem_k, elem_size) =
        unsafe {
            // il2cpp_class_array_element_size takes the *element* class (stride of one slot:
            // pointer size for references, unboxed size for structs).
            let ek = (api.class_get_element_class)(arr_k as P);
            (ek as usize, if ek.is_null() { 0 } else { (api.class_array_element_size)(ek) })
        };
    if elem_size <= 0 || elem_size > 256 {
        return Err(format!("entry size {elem_size} implausible"));
    }
    let elem = class_full(sh, api, ix, elem_k).ok_or("Entry class unresolved")?;
    // Value-type field offsets include the boxed object header.
    let hdr = ix.layout.object_header;
    let get = |n: &str| elem.fields.iter().find(|f| f.name == n && !f.is_static).cloned();
    let (Some(hash), Some(next), Some(key), Some(val)) = (get("hashCode"), get("next"), get("key"), get("value")) else {
        return Err(format!("Entry layout not recognised ({})", elem.full_name));
    };
    let len = mem::read::<usize>(entries + ix.layout.array_length_offset).ok_or("entries length unreadable")?;
    let n = (count.max(0) as usize).min(len).min(65536);
    let data = entries + ix.layout.array_header;
    let mut out = Vec::new();
    for i in 0..n {
        let e = data + i * elem_size as usize;
        // Free slots: modern .NET (fields named _freeList/_freeCount, as here) chains them with
        // next = StartOfFreeList(-3) - head, i.e. next < -1; older referencesource set hashCode = -1.
        let h = mem::read::<i32>(e + hash.offset.wrapping_sub(hdr));
        let nx = mem::read::<i32>(e + next.offset.wrapping_sub(hdr));
        if h.is_none_or(|h| h < 0) || nx.is_none_or(|n| n < -1) {
            continue;
        }
        out.push((e + key.offset.wrapping_sub(hdr), key.clone(), e + val.offset.wrapping_sub(hdr), val.clone()));
    }
    Ok(out)
}

pub(crate) fn read_resources(sh: &Shared, api: &Api, ix: &Index, battle: usize, slot: i64, snap: &mut PlayerSnapshot) -> Result<(), String> {
    let rs = obj_field(sh, api, ix, battle, "_resourceSystem")?;
    let all = obj_field(sh, api, ix, rs, "_resources")?;
    for (ka, kf, va, _) in dict_entries(sh, api, ix, all)? {
        let Kind::Enum(sz, signed, _) = kf.kind else { continue };
        if read_int(ka, sz, signed) != Some(slot) {
            continue;
        }
        let bsr = mem::read_ptr(va).filter(|&p| p != 0).ok_or("slot resources null")?;
        // Self-check: the value object's own slot id must equal its key.
        snap.slot_check = int_field(sh, api, ix, bsr, "<BattleSlotId>k__BackingField") == Some(slot);
        if !snap.slot_check {
            return Err("slot check failed: dictionary layout mismatch".into());
        }
        let per_type = obj_field(sh, api, ix, bsr, "_resources")?;
        for (rka, rkf, rva, _) in dict_entries(sh, api, ix, per_type)? {
            let name = enum_text(sh, api, rkf.kind, rka);
            let Some(r) = mem::read_ptr(rva).filter(|&p| p != 0) else { continue };
            let f32_of = |n: &str| field(sh, api, ix, r, n).ok().and_then(|(a, _)| mem::read::<f32>(a)).filter(|v| v.is_finite());
            let ignored = field(sh, api, ix, r, "Ignored").ok().and_then(|(a, _)| mem::read::<u8>(a)).unwrap_or(0) != 0;
            snap.resources.push(ResourceRow {
                name,
                balance: f32_of("Balance").unwrap_or(f32::NAN),
                limit: f32_of("Limit").unwrap_or(f32::NAN),
                ignored,
            });
        }
        return Ok(());
    }
    Err(format!("no resources entry for slot {slot}"))
}

pub fn build_snapshot(sh: &Shared) -> PlayerSnapshot {
    let mut snap = PlayerSnapshot::default();
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else {
        snap.error = "index not ready".into();
        return snap;
    };
    let r = (|| -> Result<(), String> {
        let battle_cls = sh.find_class("KingArt.BattleLib.Battle").ok_or("Battle class not found")?;
        let inst = battle_cls.fields.iter().find(|f| f.is_static && f.name == "Instance").ok_or("Battle.Instance missing")?;
        let sb = static_base(api, battle_cls.ptr);
        if sb == 0 {
            return Err("no battle loaded (Battle not initialised)".into());
        }
        let battle = mem::read_ptr(sb.wrapping_add(inst.offset)).unwrap_or(0);
        if battle == 0 {
            return Err("no battle in progress".into());
        }
        snap.battle = battle;
        snap.tick = int_field(sh, api, ix, battle, "_currentTick").unwrap_or(-1) as i32;

        let bps = obj_field(sh, api, ix, battle, "_battleParticipantSystem")?;
        let op = obj_field(sh, api, ix, bps, "<LocalOperator>k__BackingField")?;
        snap.operator = op;
        snap.name = text_field(sh, api, ix, op, "<PlayerName>k__BackingField");
        let slot = obj_field(sh, api, ix, op, "<AssignedSlot>k__BackingField")?;
        snap.slot_obj = slot;
        snap.slot = int_field(sh, api, ix, slot, "<Id>k__BackingField").ok_or("slot id unreadable")?;
        snap.team = text_field(sh, api, ix, slot, "<TeamId>k__BackingField");
        snap.faction = text_field(sh, api, ix, slot, "<Faction>k__BackingField");
        snap.sub_faction = text_field(sh, api, ix, slot, "<SubFactionId>k__BackingField");
        snap.scheme = text_field(sh, api, ix, slot, "<SetArmyPainterSchemeId>k__BackingField");
        let slot_id = snap.slot;
        read_resources(sh, api, ix, battle, slot_id, &mut snap)
    })();
    if let Err(e) = r {
        snap.error = e;
    }
    snap
}

/// Debug view of a Dictionary: entry class, layout and decoded entries.
pub fn dict_debug(sh: &Shared, dict: usize) -> String {
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return "index not ready".into() };
    let mut s = String::new();
    let head = (|| -> Result<(), String> {
        let entries = obj_field(sh, api, ix, dict, "_entries")?;
        let arr_k = mem::read_ptr(entries).ok_or("entries unreadable")?;
        let (elem_k, elem_size) =
            unsafe {
            // il2cpp_class_array_element_size takes the *element* class (stride of one slot:
            // pointer size for references, unboxed size for structs).
            let ek = (api.class_get_element_class)(arr_k as P);
            (ek as usize, if ek.is_null() { 0 } else { (api.class_array_element_size)(ek) })
        };
        let elem = class_full(sh, api, ix, elem_k).ok_or("Entry class unresolved")?;
        let _ = writeln!(s, "entries 0x{entries:X} elem {} (0x{elem_k:X}) size {elem_size} count {:?}", elem.full_name, int_field(sh, api, ix, dict, "_count"));
        for f in &elem.fields {
            let _ = writeln!(s, "  field {} {} off 0x{:X} kind {:?} static={}", f.name, f.type_name, f.offset, f.kind, f.is_static);
        }
        Ok(())
    })();
    if let Err(e) = head {
        let _ = writeln!(s, "error: {e}");
    }
    match dict_entries(sh, api, ix, dict) {
        Ok(v) => {
            for (ka, kf, va, vf) in v {
                let _ = writeln!(s, "  [{}] => {}", sh.fmt(kf.kind, ka), sh.fmt(vf.kind, va));
            }
        }
        Err(e) => {
            let _ = writeln!(s, "entries error: {e}");
        }
    }
    s
}
