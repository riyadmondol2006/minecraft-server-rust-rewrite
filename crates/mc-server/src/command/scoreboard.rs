//! Server scoreboard (vanilla `ServerScoreboard`, `Objective`, `Score`, `PlayerTeam`,
//! `ScoreboardSaveData` in `data/minecraft/scoreboard.dat`).
//!
//! State lives on the tick thread behind a mutex ([`with`]); client sync packets are produced by
//! `/scoreboard` and `/team` (`command::cmds_score`).
//!
//! OWNERSHIP: agent C.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mc_nbt::{Compound, List, Tag};
use parking_lot::Mutex;

#[derive(Clone, Debug, PartialEq)]
pub struct Objective {
    pub name: String,
    pub criteria: String,
    /// text component (NBT form)
    pub display_name: Tag,
    /// `integer` | `hearts`
    pub render_type: String,
    pub display_auto_update: bool,
    pub number_format: Option<Tag>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Score {
    pub value: i32,
    pub locked: bool,
    pub display: Option<Tag>,
    pub number_format: Option<Tag>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Team {
    pub name: String,
    pub display_name: Tag,
    pub color: Option<String>,
    pub friendly_fire: bool,
    pub see_friendly_invisibles: bool,
    pub prefix: Tag,
    pub suffix: Tag,
    pub name_tag_visibility: String,
    pub death_message_visibility: String,
    pub collision_rule: String,
    pub players: Vec<String>,
}

impl Team {
    pub fn new(name: &str) -> Team {
        Team {
            name: name.to_owned(),
            display_name: Tag::String(name.to_owned()),
            color: None,
            friendly_fire: true,
            see_friendly_invisibles: true,
            prefix: Tag::String(String::new()),
            suffix: Tag::String(String::new()),
            name_tag_visibility: "always".into(),
            death_message_visibility: "always".into(),
            collision_rule: "always".into(),
            players: Vec::new(),
        }
    }
}

#[derive(Debug, Default)]
pub struct Scoreboard {
    pub objectives: Vec<Objective>,
    /// holder → objective → score
    pub scores: BTreeMap<String, BTreeMap<String, Score>>,
    pub teams: Vec<Team>,
    /// display slot name (`list`, `sidebar`, `below_name`, `sidebar.team.red`, ...) → objective
    pub display_slots: BTreeMap<String, String>,
    pub dirty: bool,
}

impl Scoreboard {
    pub fn objective(&self, name: &str) -> Option<&Objective> {
        self.objectives.iter().find(|o| o.name == name)
    }
    pub fn has_objective(&self, name: &str) -> bool {
        self.objective(name).is_some()
    }
    pub fn get_score(&self, holder: &str, objective: &str) -> Option<i32> {
        self.scores.get(holder)?.get(objective).map(|s| s.value)
    }
    pub fn team(&self, name: &str) -> Option<&Team> {
        self.teams.iter().find(|t| t.name == name)
    }
    pub fn team_mut(&mut self, name: &str) -> Option<&mut Team> {
        self.teams.iter_mut().find(|t| t.name == name)
    }
    /// Set a score (creating it), marking the scoreboard dirty.
    pub fn set_score(&mut self, holder: &str, objective: &str, value: i32) {
        self.scores.entry(holder.to_owned()).or_default().entry(objective.to_owned()).or_default().value = value;
        self.dirty = true;
    }
    /// vanilla `getPlayersTeam(name)`
    pub fn team_of(&self, holder: &str) -> Option<String> {
        self.teams.iter().find(|t| t.players.iter().any(|p| p == holder)).map(|t| t.name.clone())
    }

    pub fn to_nbt(&self) -> Compound {
        let mut root = Compound::new();
        let objs: Vec<Compound> = self
            .objectives
            .iter()
            .map(|o| {
                let mut c = Compound::new();
                c.insert("Name".into(), Tag::String(o.name.clone()));
                c.insert("CriteriaName".into(), Tag::String(o.criteria.clone()));
                c.insert("DisplayName".into(), o.display_name.clone());
                c.insert("RenderType".into(), Tag::String(o.render_type.clone()));
                c.insert("display_auto_update".into(), Tag::Byte(o.display_auto_update as i8));
                if let Some(f) = &o.number_format {
                    c.insert("format".into(), f.clone());
                }
                c
            })
            .collect();
        root.insert("Objectives".into(), list(objs));
        let mut scores = Vec::new();
        for (holder, m) in &self.scores {
            for (obj, s) in m {
                let mut c = Compound::new();
                c.insert("Name".into(), Tag::String(holder.clone()));
                c.insert("Objective".into(), Tag::String(obj.clone()));
                c.insert("Score".into(), Tag::Int(s.value));
                c.insert("Locked".into(), Tag::Byte(s.locked as i8));
                if let Some(d) = &s.display {
                    c.insert("display".into(), d.clone());
                }
                if let Some(f) = &s.number_format {
                    c.insert("format".into(), f.clone());
                }
                scores.push(c);
            }
        }
        root.insert("PlayerScores".into(), list(scores));
        let teams: Vec<Compound> = self
            .teams
            .iter()
            .map(|t| {
                let mut c = Compound::new();
                c.insert("Name".into(), Tag::String(t.name.clone()));
                c.insert("DisplayName".into(), t.display_name.clone());
                if let Some(col) = &t.color {
                    c.insert("TeamColor".into(), Tag::String(col.clone()));
                }
                c.insert("AllowFriendlyFire".into(), Tag::Byte(t.friendly_fire as i8));
                c.insert("SeeFriendlyInvisibles".into(), Tag::Byte(t.see_friendly_invisibles as i8));
                c.insert("MemberNamePrefix".into(), t.prefix.clone());
                c.insert("MemberNameSuffix".into(), t.suffix.clone());
                c.insert("NameTagVisibility".into(), Tag::String(t.name_tag_visibility.clone()));
                c.insert("DeathMessageVisibility".into(), Tag::String(t.death_message_visibility.clone()));
                c.insert("CollisionRule".into(), Tag::String(t.collision_rule.clone()));
                c.insert("Players".into(), Tag::List(List::String(t.players.clone())));
                c
            })
            .collect();
        root.insert("Teams".into(), list(teams));
        let mut ds = Compound::new();
        for (k, v) in &self.display_slots {
            ds.insert(k.clone(), Tag::String(v.clone()));
        }
        root.insert("DisplaySlots".into(), Tag::Compound(ds));
        root
    }

    pub fn from_nbt(c: &Compound) -> Scoreboard {
        let mut sb = Scoreboard::default();
        let s = |c: &Compound, k: &str| c.get(k).and_then(|v| v.as_str()).map(str::to_owned);
        let b = |c: &Compound, k: &str, d: bool| c.get(k).and_then(|v| v.as_bool()).unwrap_or(d);
        for o in compounds(c.get("Objectives")) {
            let Some(name) = s(&o, "Name") else { continue };
            sb.objectives.push(Objective {
                display_name: o.get("DisplayName").cloned().unwrap_or_else(|| Tag::String(name.clone())),
                criteria: s(&o, "CriteriaName").unwrap_or_else(|| "dummy".into()),
                render_type: s(&o, "RenderType").unwrap_or_else(|| "integer".into()),
                display_auto_update: b(&o, "display_auto_update", false),
                number_format: o.get("format").cloned(),
                name,
            });
        }
        for e in compounds(c.get("PlayerScores")) {
            let (Some(holder), Some(obj)) = (s(&e, "Name"), s(&e, "Objective")) else { continue };
            sb.scores.entry(holder).or_default().insert(
                obj,
                Score {
                    value: e.get("Score").and_then(|v| v.as_i32()).unwrap_or(0),
                    locked: b(&e, "Locked", false),
                    display: e.get("display").cloned(),
                    number_format: e.get("format").cloned(),
                },
            );
        }
        for t in compounds(c.get("Teams")) {
            let Some(name) = s(&t, "Name") else { continue };
            let mut team = Team::new(&name);
            if let Some(d) = t.get("DisplayName") {
                team.display_name = d.clone();
            }
            team.color = s(&t, "TeamColor");
            team.friendly_fire = b(&t, "AllowFriendlyFire", true);
            team.see_friendly_invisibles = b(&t, "SeeFriendlyInvisibles", true);
            if let Some(p) = t.get("MemberNamePrefix") {
                team.prefix = p.clone();
            }
            if let Some(p) = t.get("MemberNameSuffix") {
                team.suffix = p.clone();
            }
            if let Some(v) = s(&t, "NameTagVisibility") {
                team.name_tag_visibility = v;
            }
            if let Some(v) = s(&t, "DeathMessageVisibility") {
                team.death_message_visibility = v;
            }
            if let Some(v) = s(&t, "CollisionRule") {
                team.collision_rule = v;
            }
            if let Some(Tag::List(l)) = t.get("Players") {
                team.players = l.iter().filter_map(|p| p.as_str().map(str::to_owned)).collect();
            }
            sb.teams.push(team);
        }
        if let Some(Tag::Compound(ds)) = c.get("DisplaySlots") {
            for (k, v) in ds {
                if let Some(v) = v.as_str() {
                    sb.display_slots.insert(k.clone(), v.to_owned());
                }
            }
        }
        sb
    }
}

fn list(v: Vec<Compound>) -> Tag {
    if v.is_empty() { Tag::List(List::Empty) } else { Tag::List(List::Compound(v)) }
}

fn compounds(t: Option<&Tag>) -> Vec<Compound> {
    match t {
        Some(Tag::List(l)) => l.as_compounds().to_vec(),
        _ => Vec::new(),
    }
}

struct State {
    sb: Scoreboard,
    file: Option<PathBuf>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Run `f` with the scoreboard (an empty in-memory one before [`load`]).
pub fn with<R>(f: impl FnOnce(&mut Scoreboard) -> R) -> R {
    let mut g = STATE.lock();
    let st = g.get_or_insert_with(|| State { sb: Scoreboard::default(), file: None });
    f(&mut st.sb)
}

pub fn load(world: &Path) {
    let file = world.join("data").join("minecraft").join("scoreboard.dat");
    let sb = if file.exists() {
        match mc_anvil::read_gzip_nbt(&file) {
            Ok(c) => c.get("data").and_then(|d| d.as_compound()).map(Scoreboard::from_nbt).unwrap_or_default(),
            Err(e) => {
                tracing::error!("could not read {}: {e}; scoreboard starts empty (file kept)", file.display());
                Scoreboard::default()
            }
        }
    } else {
        Scoreboard::default()
    };
    *STATE.lock() = Some(State { sb, file: Some(file) });
}

pub fn save(sync: bool) {
    let mut g = STATE.lock();
    let Some(st) = g.as_mut() else { return };
    if !st.sb.dirty {
        return;
    }
    let Some(f) = st.file.clone() else { return };
    let mut root = Compound::new();
    root.insert("DataVersion".into(), Tag::Int(mc_data::WORLD_VERSION));
    root.insert("data".into(), Tag::Compound(st.sb.to_nbt()));
    if let Some(p) = f.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    match mc_anvil::write_gzip_nbt(&f, &root, sync, true) {
        Ok(()) => st.sb.dirty = false,
        Err(e) => tracing::error!("could not save {}: {e}", f.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nbt_round_trip() {
        let mut sb = Scoreboard::default();
        sb.objectives.push(Objective {
            name: "kills".into(),
            criteria: "playerKillCount".into(),
            display_name: Tag::String("Kills".into()),
            render_type: "integer".into(),
            display_auto_update: false,
            number_format: None,
        });
        sb.scores.entry("Steve".into()).or_default().insert("kills".into(), Score { value: 3, ..Default::default() });
        let mut t = Team::new("red");
        t.players.push("Steve".into());
        sb.teams.push(t);
        sb.display_slots.insert("sidebar".into(), "kills".into());
        let back = Scoreboard::from_nbt(&sb.to_nbt());
        assert_eq!(back.get_score("Steve", "kills"), Some(3));
        assert_eq!(back.team_of("Steve").as_deref(), Some("red"));
        assert_eq!(back.objectives, sb.objectives);
        assert_eq!(back.display_slots, sb.display_slots);
    }
}
