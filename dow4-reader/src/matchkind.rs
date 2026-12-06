//! What kind of battle this is, decided one way for the stats reader, the GAMEMASTER recorder
//! and the learning track.
//!
//! The authority is the class of `Battle._commandHandler`: `LocalCommandHandler`,
//! `ReplayCommandHandler` (a replay), anything else (`RemoteCommandHandler`) = networked.
//! Human operators = `BattleParticipantSystem.<Operators>` entries that are not `AIOperator`.
//! `ScenarioModes` bit 2 (Multiplayer) is NOT used: a networked skirmish read 11, and no local
//! skirmish has been read yet to show the bit is clear there.

use crate::index::static_base;
use crate::mem;
use crate::player::{class_full, dict_entries, obj_field};
use crate::shared::Shared;

pub const LOCAL: &str = "KingArt.GameLib.Control.LocalCommandHandler";
pub const REPLAY: &str = "KingArt.GameLib.Control.ReplayCommandHandler";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MatchKind {
    /// Full class name of Battle._commandHandler ("" = unread).
    pub handler: String,
    /// Human (non-AI) operators in the battle (-1 = unread).
    pub humans: i64,
}

impl MatchKind {
    pub fn is_replay(&self) -> bool {
        self.handler == REPLAY
    }
    /// Any handler other than local or replay (RemoteCommandHandler in practice).
    pub fn is_networked(&self) -> bool {
        !self.handler.is_empty() && self.handler != LOCAL && !self.is_replay()
    }
    pub fn short_handler(&self) -> &str {
        if self.handler.is_empty() { "unknown" } else { self.handler.rsplit('.').next().unwrap_or(&self.handler) }
    }
}

/// Learning track: "networked" (its own track, never mixed), "skirmish" (ScenarioModes bit 8),
/// "mission:<scenario>", or "" when unknown.
pub fn track(networked: bool, modes: i64, scenario: &str) -> String {
    if networked {
        "networked".into()
    } else if modes >= 0 && modes & 8 != 0 {
        "skirmish".into()
    } else if modes >= 0 && !scenario.is_empty() {
        format!("mission:{scenario}")
    } else {
        String::new()
    }
}

/// Read the current battle's kind (worker thread).
pub fn read(sh: &Shared) -> Result<MatchKind, String> {
    let (api, ix) = (sh.api.get().ok_or("api not ready")?, sh.index.get().ok_or("index not ready")?);
    let battle_cls = sh.find_class("KingArt.BattleLib.Battle").ok_or("Battle class not found")?;
    let inst = battle_cls.fields.iter().find(|f| f.is_static && f.name == "Instance").ok_or("Battle.Instance missing")?;
    let sb = static_base(api, battle_cls.ptr);
    let battle = if sb == 0 { 0 } else { mem::read_ptr(sb.wrapping_add(inst.offset)).unwrap_or(0) };
    if battle == 0 {
        return Err("no battle in progress".into());
    }
    let class_name = |o: usize| mem::read_ptr(o).and_then(|k| class_full(sh, api, ix, k)).map(|c| c.full_name.clone()).unwrap_or_default();
    let handler = obj_field(sh, api, ix, battle, "_commandHandler").map(class_name).unwrap_or_default();
    let humans = obj_field(sh, api, ix, battle, "_battleParticipantSystem")
        .and_then(|bps| obj_field(sh, api, ix, bps, "<Operators>k__BackingField"))
        .and_then(|ops| dict_entries(sh, api, ix, ops))
        .map(|e| {
            e.into_iter()
                .filter_map(|(_, _, va, _)| mem::read_ptr(va).filter(|&p| p != 0))
                .filter(|&o| !class_name(o).contains("AIOperator"))
                .count() as i64
        })
        .unwrap_or(-1);
    Ok(MatchKind { handler, humans })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(h: &str, n: i64) -> MatchKind {
        MatchKind { handler: h.into(), humans: n }
    }

    #[test]
    fn kinds() {
        let remote = k("KingArt.GameLib.Control.RemoteCommandHandler", 1);
        assert!(remote.is_networked());
        assert_eq!(remote.short_handler(), "RemoteCommandHandler");
        let solo = k(LOCAL, 1);
        assert!(!solo.is_networked());
        assert!(!k(LOCAL, 2).is_networked());
        assert!(k(REPLAY, 0).is_replay() && !k(REPLAY, 0).is_networked());
        assert!(!k("", -1).is_networked());
    }

    #[test]
    fn tracks() {
        // The networked skirmish seen live: ScenarioType 11 on RemoteCommandHandler.
        assert_eq!(track(true, 11, "HiveCity_Manufactorum_HiveCity_01_Skirmish_6P_01"), "networked");
        assert_eq!(track(false, 9, "map"), "skirmish");
        assert_eq!(track(false, 5, "c02m01"), "mission:c02m01");
        assert_eq!(track(false, -1, ""), "");
    }
}
