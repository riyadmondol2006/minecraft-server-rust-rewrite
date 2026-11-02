//! Persona behaviours on top of the bot engine (`pbot.rs`). Each persona is a small state machine
//! driven once per client tick that returns the movement input and queues actions. Survival
//! rules apply: personas obtain their starting kit with `/give` (they are ops, like a staff member
//! testing a server), then dig with survival timing, place blocks, fight, eat and die like
//! players. All choices come from the bot's seeded RNG.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use mc_data::BlockState;
use mc_protocol::types::Direction;

use crate::pbot::{Bot, Item, Rng, item_id, offset};
use crate::physics::{self, Input};
use crate::world::ClientWorld;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Explorer,
    Miner,
    Builder,
    Fighter,
    Redstoner,
    Chatter,
    Afk,
    Churn,
    Storm,
}

impl Kind {
    pub const ALL: [Kind; 9] =
        [Kind::Explorer, Kind::Miner, Kind::Builder, Kind::Fighter, Kind::Redstoner, Kind::Chatter, Kind::Afk, Kind::Churn, Kind::Storm];
    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.iter().copied().find(|k| format!("{k:?}").eq_ignore_ascii_case(s))
    }
    pub fn prefix(self) -> &'static str {
        match self {
            Kind::Explorer => "Exp",
            Kind::Miner => "Min",
            Kind::Builder => "Bld",
            Kind::Fighter => "Fgt",
            Kind::Redstoner => "Red",
            Kind::Chatter => "Cht",
            Kind::Afk => "Afk",
            Kind::Churn => "Chn",
            Kind::Storm => "Stm",
        }
    }
}

/// Personas that need block data (others only keep chunks around themselves).
pub fn needs_world(k: Kind) -> bool {
    !matches!(k, Kind::Afk | Kind::Storm)
}

pub fn is_falling_block(s: BlockState) -> bool {
    let n = s.block().name();
    n.ends_with("sand") || n.ends_with("gravel") || n.ends_with("concrete_powder") || n == "minecraft:anvil"
}

// ------------------------------------------------------------------ tools

struct Rule {
    blocks: Vec<String>,
    speed: Option<f32>,
    correct: Option<bool>,
}
struct Tool {
    rules: Vec<Rule>,
    default_speed: f32,
}

fn tools() -> &'static HashMap<i32, Tool> {
    static T: OnceLock<HashMap<i32, Tool>> = OnceLock::new();
    T.get_or_init(|| {
        let mut m = HashMap::new();
        for id in 0..mc_data::registries::ITEM.len() as u32 {
            let Some(it) = mc_data::properties::Item::from_id(id) else { continue };
            let js = it.properties().components_json;
            if !js.contains("minecraft:tool") {
                continue;
            }
            let Ok(v) = serde_json::from_str::<serde_json::Value>(js) else { continue };
            let t = &v["minecraft:tool"];
            let mut rules = Vec::new();
            for r in t["rules"].as_array().into_iter().flatten() {
                let blocks = match &r["blocks"] {
                    serde_json::Value::String(s) => vec![s.clone()],
                    serde_json::Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect(),
                    _ => vec![],
                };
                rules.push(Rule { blocks, speed: r["speed"].as_f64().map(|f| f as f32), correct: r["correct_for_drops"].as_bool() });
            }
            m.insert(id as i32, Tool { rules, default_speed: t["default_mining_speed"].as_f64().unwrap_or(1.0) as f32 });
        }
        m
    })
}

fn rule_matches(w: &ClientWorld, r: &Rule, s: BlockState) -> bool {
    r.blocks.iter().any(|b| if let Some(tag) = b.strip_prefix('#') { w.in_tag(tag, s) } else { s.block().name() == b })
}

/// vanilla Tool.getMiningSpeed / isCorrectForDrops for an item (1.0 / false without a tool).
pub fn tool_speed(w: &ClientWorld, item: Item, s: BlockState) -> (f32, bool) {
    let Some(t) = (!item.is_empty()).then(|| tools().get(&item.id)).flatten() else { return (1.0, false) };
    let speed = t.rules.iter().find(|r| r.speed.is_some() && rule_matches(w, r, s)).and_then(|r| r.speed).unwrap_or(t.default_speed);
    let correct = t.rules.iter().find(|r| r.correct.is_some() && rule_matches(w, r, s)).and_then(|r| r.correct).unwrap_or(false);
    (speed, correct)
}

fn select_best_tool(b: &mut Bot, s: BlockState) {
    let mut best = (b.held, -1.0f32);
    for i in 0..9u8 {
        let it = b.hotbar(i);
        let (sp, ok) = tool_speed(&b.world, it, s);
        let score = sp + if ok { 0.5 } else { 0.0 } - if it.is_empty() { 0.0 } else { 0.01 };
        if score > best.1 {
            best = (i, score);
        }
    }
    b.select_hotbar(best.0);
}

fn select_item(b: &mut Bot, id: i32) -> bool {
    for i in 0..9u8 {
        if b.hotbar(i).id == id && !b.hotbar(i).is_empty() {
            b.select_hotbar(i);
            return true;
        }
    }
    false
}

// ------------------------------------------------------------------ persona

const PHRASES: &[&str] = &[
    "hi all",
    "anyone want to trade?",
    "lag?",
    "nice build",
    "where is the village",
    "brb",
    "gg",
    "who has iron",
    "going mining",
    "night is coming",
    "watch out creeper",
    "lol",
    "I found diamonds!",
    "need food",
    "tp me pls",
    "server feels smooth today",
    "how do I craft a piston",
    "back",
    "afk 5 min",
    "anyone seen my dog",
];

#[derive(Clone, Debug)]
enum Plan {
    /// Wait for spawn/inventory, request the kit, pick a site.
    Setup,
    Explore {
        heading: f32,
        until: u64,
    },
    Mine {
        dir: (i32, i32),
        descending: bool,
        steps_left: u32,
        steps: u32,
    },
    Build(Box<BuildState>),
    Fight {
        next_summon: u64,
    },
    Red {
        built: bool,
        base: (i32, i32, i32),
        next_action: u64,
        lever_next: bool,
        check: Option<(u64, u8)>,
    },
    Chat {
        next: u64,
        heading: f32,
        until_turn: u64,
    },
    Idle {
        next_look: u64,
    },
}

#[derive(Clone, Debug)]
struct BuildState {
    c: (i32, i32, i32),
    step: BStep,
    queue: Vec<(i32, i32, i32)>,
    placed: Vec<(i32, i32, i32)>,
    wait: u64,
    furnace_loaded_at: u64,
    slot_memo: usize,
    count_before: i32,
    /// The hut area was levelled with /fill (real builders terraform; sites near the spawn
    /// are often on slopes).
    leveled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum BStep {
    GotoCenter,
    Walls,
    Door,
    Exit,
    Stations,
    Chest(u8),
    Craft(u8),
    FurnaceLoad(u8),
    Wander,
    FurnaceTake(u8),
    Teardown,
    Collect(u8),
    Move,
}

pub struct Persona {
    pub kind: Kind,
    plan: Plan,
    site: Option<(i32, i32, i32)>,
    site_requested_at: u64,
    kit_requested_at: Option<u64>,
    eating_until: u64,
    stuck: u32,
    last_feet: (i32, i32, i32),
    sessions: u32,
    target_y: i32,
}

impl Persona {
    pub fn new(kind: Kind, rng: &mut Rng) -> Persona {
        let target_y = -10 - rng.below(44) as i32;
        Persona {
            kind,
            plan: Plan::Setup,
            site: None,
            site_requested_at: 0,
            kit_requested_at: None,
            eating_until: 0,
            stuck: 0,
            last_feet: (0, 0, 0),
            sessions: 0,
            target_y,
        }
    }

    pub fn on_session_start(&mut self, b: &mut Bot) {
        self.sessions += 1;
        self.kit_requested_at = None;
        self.eating_until = 0;
        // after a reconnect go back to setup (re-check kit and position); keep the site
        self.plan = Plan::Setup;
        b.world.full_radius = 4;
        if let Some(s) = self.site
            && !b.world.anchors.contains(&(s.0 >> 4, s.2 >> 4))
        {
            b.world.anchors.push((s.0 >> 4, s.2 >> 4));
        }
    }

    /// Churn bots stay for a random time, then quit.
    pub fn session_deadline(&mut self, b: &mut Bot) -> Option<std::time::Instant> {
        match self.kind {
            Kind::Churn => Some(std::time::Instant::now() + Duration::from_secs(b.rng.range(15, 90))),
            _ => None,
        }
    }

    pub fn offline_time(&mut self, b: &mut Bot) -> Duration {
        Duration::from_secs(b.rng.range(2, 10))
    }

    fn kit(&self) -> &'static [(&'static str, u32)] {
        match self.kind {
            Kind::Explorer | Kind::Churn => &[("bread", 32)],
            Kind::Miner => &[("iron_pickaxe", 2), ("iron_shovel", 1), ("torch", 64), ("bread", 32)],
            Kind::Builder => &[
                ("oak_planks", 192),
                ("iron_axe", 1),
                ("chest", 1),
                ("crafting_table", 1),
                ("furnace", 1),
                ("coal", 8),
                ("raw_iron", 8),
                ("bread", 16),
            ],
            Kind::Fighter => &[("iron_sword", 1), ("cooked_beef", 32)],
            _ => &[],
        }
    }

    /// Nominal site for this bot around world spawn (deterministic).
    fn nominal_site(&self, b: &Bot) -> Option<(i32, i32)> {
        nominal_site_of(self.kind, b.cfg.index, b.spawn?)
    }

    /// Candidate sites must keep 20 blocks from every other persona's nominal site (the
    /// redstoner's /fill and the fighter's mobs would otherwise wreck a neighbour's build).
    fn site_free(&self, b: &Bot, x: i32, z: i32) -> bool {
        let Some(sp) = b.spawn else { return true };
        b.cfg.others.iter().filter(|o| !(o.0 == self.kind && o.1 == b.cfg.index)).all(|&(k, i)| match nominal_site_of(k, i, sp) {
            Some((nx, nz)) if matches!(k, Kind::Miner | Kind::Builder | Kind::Fighter | Kind::Redstoner) => {
                (nx - x).abs().max((nz - z).abs()) >= 20
            }
            _ => true,
        })
    }

    pub fn tick(&mut self, b: &mut Bot) -> Input {
        if !b.inventory_ready {
            return Input::default();
        }
        // anchors for full block data: our site (or where we stand)
        if let Some(n) = self.nominal_site(b)
            && !b.world.anchors.contains(&(n.0 >> 4, n.1 >> 4))
        {
            b.world.anchors.push((n.0 >> 4, n.1 >> 4));
        }
        if b.tick.is_multiple_of(20) {
            let f = b.feet();
            if f == self.last_feet {
                self.stuck += 1;
            } else {
                self.stuck = 0;
            }
            self.last_feet = f;
        }
        // eating (food first, like players)
        if b.tick < self.eating_until {
            return Input::default();
        }
        let hungry = match self.kind {
            Kind::Fighter => b.food < 18 || (b.health < 14.0 && b.food < 20),
            Kind::Afk | Kind::Storm | Kind::Chatter | Kind::Redstoner => false,
            _ => b.food <= 14,
        };
        if hungry && b.dig.is_none() && b.menu.is_none() && b.nearest_hostile(4.0).is_none() {
            for f in ["cooked_beef", "bread"] {
                if select_item(b, item_id(f)) {
                    b.use_item();
                    b.st().eats_started += 1;
                    self.eating_until = b.tick + 36;
                    let before = b.count_item(item_id(f));
                    let _ = before;
                    return Input::default();
                }
            }
        }
        match self.plan.clone() {
            Plan::Setup => self.setup(b),
            Plan::Explore { heading, until } => self.explore(b, heading, until),
            Plan::Mine { dir, descending, steps_left, steps } => self.mine(b, dir, descending, steps_left, steps),
            Plan::Build(s) => self.build(b, *s),
            Plan::Fight { next_summon } => self.fight(b, next_summon),
            Plan::Red { built, base, next_action, lever_next, check } => self.redstone(b, built, base, next_action, lever_next, check),
            Plan::Chat { next, heading, until_turn } => self.chatter(b, next, heading, until_turn),
            Plan::Idle { next_look } => self.idle(b, next_look),
        }
    }

    // ---------------------------------------------------------------- setup

    fn setup(&mut self, b: &mut Bot) -> Input {
        if b.tick < 40 || b.spawn.is_none() {
            return Input::default();
        }
        // kit
        let missing: Vec<(&str, u32)> = self
            .kit()
            .iter()
            .copied()
            .filter(|(n, c)| {
                let have = b.count_item(item_id(n));
                have < (*c as i32).clamp(1, 8)
            })
            .collect();
        if !missing.is_empty() {
            let due = self.kit_requested_at.is_none_or(|t| b.tick - t > 400);
            if due {
                for (n, c) in &missing {
                    b.command(&format!("give @s minecraft:{n} {c}"));
                }
                self.kit_requested_at = Some(b.tick);
            }
            if b.tick - self.kit_requested_at.unwrap_or(0) < 60 {
                return Input::default();
            }
        }
        // site
        match self.kind {
            Kind::Explorer => {
                let h = b.rng.below(360) as f32;
                self.plan = Plan::Explore { heading: h, until: b.tick + b.rng.range(600, 1800) };
            }
            Kind::Chatter | Kind::Churn => {
                self.plan = Plan::Chat { next: b.tick + b.rng.range(100, 400), heading: b.rng.below(360) as f32, until_turn: 0 };
            }
            Kind::Afk | Kind::Storm => {
                self.plan = Plan::Idle { next_look: b.tick + b.rng.range(200, 600) };
            }
            _ => {
                if !self.ensure_at_site(b) {
                    return Input::default();
                }
                let s = self.site.expect("site set");
                self.plan = match self.kind {
                    Kind::Miner => {
                        let dirs = [(1, 0), (0, 1), (-1, 0), (0, -1)];
                        let d = dirs[b.rng.below(4) as usize];
                        Plan::Mine { dir: d, descending: b.feet().1 > self.target_y, steps_left: b.rng.range(32, 64) as u32, steps: 0 }
                    }
                    Kind::Builder => Plan::Build(Box::new(BuildState {
                        c: s,
                        step: BStep::GotoCenter,
                        queue: vec![],
                        placed: vec![],
                        wait: 0,
                        furnace_loaded_at: 0,
                        slot_memo: 0,
                        count_before: 0,
                        leveled: false,
                    })),
                    Kind::Fighter => Plan::Fight { next_summon: b.tick + b.rng.range(100, 300) },
                    Kind::Redstoner => Plan::Red { built: false, base: s, next_action: b.tick + 60, lever_next: true, check: None },
                    _ => Plan::Idle { next_look: b.tick + 200 },
                };
            }
        }
        Input::default()
    }

    /// Choose a surface site near the nominal one and teleport there (once per session if far).
    fn ensure_at_site(&mut self, b: &mut Bot) -> bool {
        if self.site.is_none() {
            let Some((nx, nz)) = self.nominal_site(b) else { return false };
            if !b.world.has_full(nx >> 4, nz >> 4) {
                return false;
            }
            // the redstoner levels its own platform with /fill; the builder needs level ground
            // builders and redstoners level their own area with /fill
            let flat_needed = false;
            let mut found = None;
            let rings = if self.kind == Kind::Redstoner { 5 } else { 16 };
            'search: for r in 0..rings {
                for i in 0..(8 * r.max(1)) {
                    let a = i as f64 / (8 * r.max(1)) as f64 * std::f64::consts::TAU;
                    let (x, z) = (nx + (a.cos() * r as f64 * 3.0) as i32, nz + (a.sin() * r as f64 * 3.0) as i32);
                    if !self.site_free(b, x, z) {
                        continue;
                    }
                    if let Some(y) = good_ground(&b.world, x, z, flat_needed) {
                        found = Some((x, y, z));
                        break 'search;
                    }
                }
            }
            let Some(s) = found else {
                if b.tick.is_multiple_of(200) {
                    b.st().bot_errors.add("no suitable site found near the nominal site");
                }
                return false;
            };
            self.site = Some(s);
            if !b.world.anchors.contains(&(s.0 >> 4, s.2 >> 4)) {
                b.world.anchors.push((s.0 >> 4, s.2 >> 4));
            }
        }
        let s = self.site.expect("site");
        let p = b.pos();
        let d = ((p[0] - (s.0 as f64 + 0.5)).powi(2) + (p[2] - (s.2 as f64 + 0.5)).powi(2)).sqrt();
        if d > 3.0 || (p[1] - s.1 as f64).abs() > 2.0 {
            if b.tick.saturating_sub(self.site_requested_at) > 200 {
                // stand on the current top block of the site column
                let y = b.world.top(s.0, s.2).map(|t| t.0 + 1).unwrap_or(s.1);
                b.command(&format!("tp @s {}.5 {} {}.5", s.0, y, s.2));
                self.site_requested_at = b.tick;
            }
            return false;
        }
        true
    }

    // ---------------------------------------------------------------- movement helpers

    /// Walk toward `t`; returns input (jumps over 1-block steps).
    fn walk_to(&mut self, b: &mut Bot, t: [f64; 3], sprint: bool) -> Input {
        let p = b.pos();
        b.body.yaw = physics::yaw_to(p, t);
        b.body.pitch = 0.0;
        let d = ((t[0] - p[0]).powi(2) + (t[2] - p[2]).powi(2)).sqrt();
        let fw = if d < 0.4 {
            0.0
        } else if d < 1.0 {
            0.3
        } else {
            1.0
        };
        let jump = b.body.horizontal_collision && b.body.on_ground || b.body.in_water;
        Input { forward: fw, jump, sprint: sprint && d > 4.0, ..Default::default() }
    }

    // ---------------------------------------------------------------- explorer

    fn explore(&mut self, b: &mut Bot, mut heading: f32, mut until: u64) -> Input {
        let p = b.pos();
        if let Some((sx, _, sz)) = b.spawn {
            let d = ((p[0] - sx as f64).powi(2) + (p[2] - sz as f64).powi(2)).sqrt();
            if d > 1500.0 {
                heading = physics::yaw_to(p, [sx as f64, p[1], sz as f64]) + b.rng.range(0, 60) as f32 - 30.0;
                until = b.tick + 600;
            }
        }
        let r = (heading as f64).to_radians();
        let dir = (-r.sin(), r.cos());
        let ahead = (p[0] + dir.0 * 1.2, p[2] + dir.1 * 1.2);
        let (ax, az) = (ahead.0.floor() as i32, ahead.1.floor() as i32);
        let feet = p[1].floor() as i32;
        let mut turn = false;
        let mut jump = b.rng.chance(0.01);
        match b.world.top(ax, az) {
            None if !b.world.loaded(ax >> 4, az >> 4) => turn = true,
            None => {}
            Some((ty, ts)) => {
                if ts.has_fluid() && !b.body.in_water && ty >= feet - 2 {
                    turn = true;
                } else if ty > feet {
                    // the ground is at feet - 1: a block at `feet` is a jumpable step, higher is a wall
                    turn = true;
                } else if ty == feet {
                    let clear = (1..=2).all(|k| b.world.block(ax, ty + k, az).is_some_and(|s| s.collision_shapes().is_empty()));
                    if clear { jump = true } else { turn = true }
                } else if ty < feet - 4 {
                    turn = true;
                }
            }
        }
        if b.body.in_water || b.body.in_lava {
            jump = true;
        }
        if self.stuck >= 3 {
            turn = true;
            self.stuck = 0;
            b.st().stuck_events += 1;
        }
        if turn || b.tick >= until {
            heading = (heading + 90.0 + b.rng.below(180) as f32) % 360.0;
            until = b.tick + b.rng.range(600, 1800);
        }
        b.body.yaw = heading;
        b.body.pitch = 0.0;
        self.plan = Plan::Explore { heading, until };
        if b.tick.is_multiple_of(200) {
            b.st().bump("explore_ticks_200", 1);
        }
        Input { forward: 1.0, jump, sprint: true, ..Default::default() }
    }

    // ---------------------------------------------------------------- miner

    fn mine(&mut self, b: &mut Bot, mut dir: (i32, i32), mut descending: bool, mut steps_left: u32, mut steps: u32) -> Input {
        if !self.ensure_tool(b, "iron_pickaxe") {
            return Input::default();
        }
        if b.dig.is_some() {
            return Input::default();
        }
        let (bx, by, bz) = b.feet();
        if descending && by <= self.target_y {
            descending = false;
        }
        let (nx, nz) = (bx + dir.0, bz + dir.1);
        let ny = if descending { by - 1 } else { by };
        let cells: Vec<(i32, i32, i32)> =
            if descending { vec![(nx, by + 1, nz), (nx, by, nz), (nx, by - 1, nz)] } else { vec![(nx, by + 1, nz), (nx, by, nz)] };
        let floor = (nx, ny - 1, nz);
        let mut turn = false;
        for c in cells.iter().chain(std::iter::once(&floor)) {
            match b.exact(*c) {
                None => turn = true,
                Some(s) => {
                    if b.near_fluid(*c) || s.has_fluid() || s.hardness() < 0.0 {
                        turn = true;
                    }
                }
            }
        }
        if !turn && b.exact(floor).is_some_and(|s| s.collision_shapes().is_empty()) {
            // no floor (cave): avoid falling
            turn = true;
        }
        if self.stuck >= 10 {
            turn = true;
            self.stuck = 0;
            b.st().stuck_events += 1;
        }
        if turn {
            dir = if b.rng.chance(0.5) { (-dir.1, dir.0) } else { (dir.1, -dir.0) };
            // keep mining near the site: head back when far
            if let Some(s) = self.site
                && ((bx - s.0).abs() > 48 || (bz - s.2).abs() > 48)
            {
                dir = if (bx - s.0).abs() > (bz - s.2).abs() { ((s.0 - bx).signum(), 0) } else { (0, (s.2 - bz).signum()) };
            }
            steps_left = b.rng.range(16, 48) as u32;
            self.plan = Plan::Mine { dir, descending, steps_left, steps };
            return Input::default();
        }
        for c in &cells {
            if let Some(s) = b.exact(*c)
                && !s.collision_shapes().is_empty()
            {
                select_best_tool(b, s);
                if b.start_dig(*c) {
                    b.st().bump("blocks_mined", 1);
                }
                self.plan = Plan::Mine { dir, descending, steps_left, steps };
                return Input::default();
            }
        }
        // walk into the next cell
        let t = [nx as f64 + 0.5, ny as f64, nz as f64 + 0.5];
        let inp = self.walk_to(b, t, false);
        let f = b.feet();
        if (f.0, f.2) == (nx, nz) && (f.1 == ny || !descending) && b.body.on_ground {
            steps += 1;
            steps_left = steps_left.saturating_sub(1);
            if steps.is_multiple_of(10) && select_item(b, item_id("torch")) {
                let fl = (f.0, f.1 - 1, f.2);
                if b.exact(fl).is_some_and(|s| !s.collision_shapes().is_empty()) && b.exact(f).is_some_and(|s| s.is_air()) {
                    b.place(fl, Direction::Up, BlockState::parse("minecraft:torch").unwrap_or(BlockState::AIR));
                    b.st().bump("torches", 1);
                }
            }
            if steps_left == 0 && !descending {
                dir = if b.rng.chance(0.5) { (-dir.1, dir.0) } else { (dir.1, -dir.0) };
                steps_left = b.rng.range(24, 64) as u32;
            }
        }
        self.plan = Plan::Mine { dir, descending, steps_left, steps };
        Input { forward: inp.forward.min(0.6), jump: false, ..inp }
    }

    fn ensure_tool(&mut self, b: &mut Bot, name: &str) -> bool {
        let id = item_id(name);
        if b.count_item(id) > 0 {
            return true;
        }
        if self.kit_requested_at.is_none_or(|t| b.tick - t > 400) {
            b.command(&format!("give @s minecraft:{name} 1"));
            self.kit_requested_at = Some(b.tick);
        }
        false
    }

    // ---------------------------------------------------------------- builder

    fn build(&mut self, b: &mut Bot, mut s: BuildState) -> Input {
        let planks = item_id("oak_planks");
        let (cx, y0, cz) = s.c;
        let center = [cx as f64 + 0.5, y0 as f64, cz as f64 + 0.5];
        let mut inp = Input::default();
        if b.tick < s.wait {
            self.plan = Plan::Build(Box::new(s));
            return inp;
        }
        match s.step {
            BStep::GotoCenter if !s.leveled => {
                // dirt floor under the hut and its station row, air above (identical on both servers)
                b.command(&format!("fill {} {} {} {} {} {} minecraft:dirt", cx - 3, y0 - 1, cz - 3, cx + 5, y0 - 1, cz + 3));
                b.command(&format!("fill {} {} {} {} {} {} minecraft:air", cx - 3, y0, cz - 3, cx + 5, y0 + 4, cz + 3));
                s.leveled = true;
                s.wait = b.tick + 20;
            }
            BStep::GotoCenter => {
                let p = b.pos();
                if ((p[0] - center[0]).powi(2) + (p[2] - center[2]).powi(2)).sqrt() < 0.35 && b.body.on_ground {
                    s.queue = hut_plan(b, s.c);
                    s.placed.clear();
                    s.step = BStep::Walls;
                } else if self.stuck >= 5 {
                    self.stuck = 0;
                    self.site_requested_at = 0;
                    self.plan = Plan::Setup;
                    return inp;
                } else {
                    inp = self.walk_to(b, center, false);
                }
            }
            BStep::Walls => {
                if s.queue.is_empty() {
                    s.step = BStep::Door;
                } else if b.tick.is_multiple_of(4) {
                    let cell = s.queue[0];
                    let cur = b.exact(cell);
                    if cur.is_some_and(|c| !c.collision_shapes().is_empty()) {
                        s.queue.remove(0);
                        s.placed.push(cell);
                    } else {
                        let below = (cell.0, cell.1 - 1, cell.2);
                        let below_solid = b.exact(below).is_some_and(|c| !c.collision_shapes().is_empty());
                        if !below_solid {
                            // wait for the support block (or give up on this cell after a while)
                            if b.tick.is_multiple_of(80) {
                                s.queue.remove(0);
                            }
                        } else if select_item(b, planks) {
                            b.place(below, Direction::Up, BlockState::parse("minecraft:oak_planks").unwrap_or(BlockState::AIR));
                            s.wait = b.tick + 4;
                            // the cell is retried until confirmed
                            if b.tick.is_multiple_of(40) {
                                s.queue.rotate_left(1);
                            }
                        } else {
                            s.queue.clear();
                        }
                    }
                }
            }
            BStep::Door => {
                let door = [(cx + 2, y0 + 1, cz), (cx + 2, y0, cz)];
                if let Some(c) = door.iter().find(|c| b.exact(**c).is_some_and(|s| !s.collision_shapes().is_empty())) {
                    if b.dig.is_none() {
                        select_item(b, item_id("iron_axe"));
                        b.start_dig(*c);
                    }
                } else if b.dig.is_none() {
                    s.step = BStep::Exit;
                    b.st().bump("huts_built", 1);
                }
            }
            BStep::Exit => {
                let t = [cx as f64 + 3.5, y0 as f64, cz as f64 + 0.5];
                let p = b.pos();
                if ((p[0] - t[0]).powi(2) + (p[2] - t[2]).powi(2)).sqrt() < 0.4 {
                    s.step = BStep::Stations;
                    s.queue = vec![(cx + 4, y0, cz + 1), (cx + 4, y0, cz), (cx + 4, y0, cz - 1)];
                } else if self.stuck >= 6 {
                    self.stuck = 0;
                    s.step = BStep::Teardown;
                } else {
                    inp = self.walk_to(b, t, false);
                }
            }
            BStep::Stations => {
                let items = ["chest", "crafting_table", "furnace"];
                let idx = 3 - s.queue.len();
                if let Some(&cell) = s.queue.first() {
                    let name = items[idx.min(2)];
                    let have = b.exact(cell);
                    if have.is_some_and(|h| h.block().name() == format!("minecraft:{name}")) {
                        s.queue.remove(0);
                        s.placed.push(cell);
                    } else if b.tick.is_multiple_of(10) {
                        let below = (cell.0, cell.1 - 1, cell.2);
                        if !b.exact(below).is_some_and(|c| !c.collision_shapes().is_empty()) || !select_item(b, item_id(name)) {
                            s.queue.remove(0);
                        } else {
                            b.place(below, Direction::Up, BlockState::parse(&format!("minecraft:{name}")).unwrap_or(BlockState::AIR));
                            s.wait = b.tick + 10;
                        }
                    }
                } else {
                    s.step = BStep::Chest(0);
                }
            }
            BStep::Chest(k) => {
                let chest = (cx + 4, y0, cz + 1);
                s = self.chest_roundtrip(b, s, chest, k);
            }
            BStep::Craft(k) => {
                let table = (cx + 4, y0, cz);
                s = self.craft_sticks(b, s, table, k);
            }
            BStep::FurnaceLoad(k) => {
                let f = (cx + 4, y0, cz - 1);
                s = self.furnace_load(b, s, f, k);
            }
            BStep::Wander => {
                if b.tick > s.furnace_loaded_at + 20 * 85 {
                    s.step = BStep::FurnaceTake(0);
                } else {
                    // wander around the hut and place/break a block now and then
                    let a = (b.tick / 60) as f64 * 0.9;
                    let t = [cx as f64 + 0.5 + a.cos() * 4.5, y0 as f64, cz as f64 + 0.5 + a.sin() * 4.5];
                    inp = self.walk_to(b, t, false);
                    if b.tick % 200 == 100 && b.dig.is_none() {
                        let f = b.feet();
                        let cell = (f.0 + 1, f.1, f.2 + 1);
                        if b.exact(cell).is_some_and(|c| c.is_air())
                            && b.exact((cell.0, cell.1 - 1, cell.2)).is_some_and(|c| !c.collision_shapes().is_empty())
                            && select_item(b, planks)
                        {
                            b.place(
                                (cell.0, cell.1 - 1, cell.2),
                                Direction::Up,
                                BlockState::parse("minecraft:oak_planks").unwrap_or(BlockState::AIR),
                            );
                            s.placed.push(cell);
                        }
                    }
                }
            }
            BStep::FurnaceTake(k) => {
                let f = (cx + 4, y0, cz - 1);
                let stand = [cx as f64 + 3.5, y0 as f64, cz as f64 + 0.5];
                let p = b.pos();
                if k == 0
                    && b.menu.is_none()
                    && b.menu_opened_at.is_none()
                    && ((p[0] - stand[0]).powi(2) + (p[2] - stand[2]).powi(2)).sqrt() > 0.8
                    && self.stuck < 4
                {
                    inp = self.walk_to(b, stand, false);
                } else {
                    s = self.furnace_take(b, s, f, k);
                }
            }
            BStep::Teardown => {
                let p = b.pos();
                if ((p[0] - center[0]).powi(2) + (p[2] - center[2]).powi(2)).sqrt() > 1.2 {
                    inp = self.walk_to(b, center, false);
                    if self.stuck >= 6 {
                        self.stuck = 0;
                        s.step = BStep::Move;
                    }
                } else if b.dig.is_none() {
                    // top layer first; stations last
                    s.placed.sort_by_key(|c| (-c.1, (c.0 - cx).abs() > 3));
                    while let Some(&c) = s.placed.first() {
                        if b.exact(c).is_some_and(|st| !st.collision_shapes().is_empty()) {
                            break;
                        }
                        s.placed.remove(0);
                    }
                    if let Some(&c) = s.placed.first() {
                        if let Some(st) = b.exact(c) {
                            select_best_tool(b, st);
                        }
                        if !b.start_dig(c) {
                            s.placed.remove(0);
                        }
                    } else {
                        s.step = BStep::Collect(0);
                        b.st().bump("huts_torn_down", 1);
                    }
                }
            }
            BStep::Collect(k) => {
                let pts =
                    [(2.5, 0.5), (2.5, 2.5), (0.5, 2.5), (-1.5, 2.5), (-1.5, 0.5), (-1.5, -1.5), (0.5, -1.5), (2.5, -1.5), (4.5, 0.5)];
                if (k as usize) < pts.len() {
                    let t = [cx as f64 + pts[k as usize].0, y0 as f64, cz as f64 + pts[k as usize].1];
                    let p = b.pos();
                    if ((p[0] - t[0]).powi(2) + (p[2] - t[2]).powi(2)).sqrt() < 0.6 || self.stuck >= 3 {
                        self.stuck = 0;
                        s.step = BStep::Collect(k + 1);
                    } else {
                        inp = self.walk_to(b, t, false);
                    }
                } else {
                    s.step = BStep::Move;
                }
            }
            BStep::Move => {
                // next hut 10 blocks away, staying within ~32 blocks of the nominal site
                let n = self.nominal_site(b).unwrap_or((cx, cz));
                let a = b.rng.f() * std::f64::consts::TAU;
                let mut nx = cx + (a.cos() * 10.0) as i32;
                let mut nz = cz + (a.sin() * 10.0) as i32;
                if (nx - n.0).abs() > 32 || (nz - n.1).abs() > 32 {
                    nx = n.0;
                    nz = n.1;
                }
                self.site = None;
                let mut found = None;
                for r in 0..6i32 {
                    for (dx, dz) in [(0, 0), (r, 0), (-r, 0), (0, r), (0, -r), (r, r), (-r, -r)] {
                        if !self.site_free(b, nx + dx * 2, nz + dz * 2) {
                            continue;
                        }
                        if let Some(y) = good_ground(&b.world, nx + dx * 2, nz + dz * 2, false) {
                            found = Some((nx + dx * 2, y, nz + dz * 2));
                            break;
                        }
                    }
                    if found.is_some() {
                        break;
                    }
                }
                match found {
                    Some(c) => {
                        self.site = Some(c);
                        s = BuildState {
                            c,
                            step: BStep::GotoCenter,
                            queue: vec![],
                            placed: vec![],
                            wait: 0,
                            furnace_loaded_at: 0,
                            slot_memo: 0,
                            count_before: 0,
                            leveled: false,
                        };
                    }
                    None => {
                        self.plan = Plan::Setup;
                        return inp;
                    }
                }
            }
        }
        self.plan = Plan::Build(Box::new(s));
        inp
    }

    /// Open a container block and wait until its contents arrived; Some(true) when ready.
    fn menu_ready(&self, b: &mut Bot, pos: (i32, i32, i32), kind_suffix: &str, s: &mut BuildState) -> Option<bool> {
        if let Some(m) = &b.menu {
            if m.kind.ends_with(kind_suffix) && !m.slots.is_empty() {
                return Some(true);
            }
            return None;
        }
        if b.menu_opened_at.is_none() {
            if b.exact(pos).is_some_and(|st| {
                st.block().name().ends_with(kind_suffix.trim_start_matches("generic_9x3").trim_start_matches(':'))
                    || kind_suffix == "generic_9x3"
            }) {
                b.open_container(pos);
                s.wait = b.tick + 4;
                return None;
            }
            return Some(false);
        }
        None
    }

    fn chest_roundtrip(&mut self, b: &mut Bot, mut s: BuildState, chest: (i32, i32, i32), k: u8) -> BuildState {
        let planks = item_id("oak_planks");
        match k {
            0 => match self.menu_ready(b, chest, "generic_9x3", &mut s) {
                Some(true) => {
                    s.count_before = b.count_item(planks);
                    let Some(inv) = b.find_slot(planks) else {
                        b.close_menu();
                        s.step = BStep::Craft(0);
                        return s;
                    };
                    s.slot_memo = inv;
                    if let Some(ms) = b.menu_slot_of_inv(inv) {
                        b.click(ms, 0);
                        b.click(0, 0);
                    }
                    s.step = BStep::Chest(1);
                    s.wait = b.tick + 10;
                }
                Some(false) => s.step = BStep::Craft(0),
                None => {
                    if b.tick > s.wait + 60 {
                        s.step = BStep::Craft(0);
                    }
                }
            },
            1 => {
                if b.menu.is_some() {
                    b.click(0, 0);
                    if let Some(ms) = b.menu_slot_of_inv(s.slot_memo) {
                        b.click(ms, 0);
                    }
                }
                s.step = BStep::Chest(2);
                s.wait = b.tick + 6;
            }
            _ => {
                b.close_menu();
                if b.count_item(planks) == s.count_before && b.carried.is_empty() {
                    b.st().bump("chest_roundtrips_ok", 1);
                } else {
                    b.st().bump("chest_roundtrips_mismatch", 1);
                }
                s.step = BStep::Craft(0);
                s.wait = b.tick + 4;
            }
        }
        s
    }

    fn craft_sticks(&mut self, b: &mut Bot, mut s: BuildState, table: (i32, i32, i32), k: u8) -> BuildState {
        let planks = item_id("oak_planks");
        let sticks = item_id("stick");
        match k {
            0 => match self.menu_ready(b, table, "crafting", &mut s) {
                Some(true) => {
                    s.count_before = b.count_item(sticks);
                    let Some(inv) = b.find_slot(planks) else {
                        b.close_menu();
                        s.step = BStep::FurnaceLoad(0);
                        return s;
                    };
                    s.slot_memo = inv;
                    if let Some(ms) = b.menu_slot_of_inv(inv) {
                        b.click(ms, 0);
                        b.click(1, 1);
                        b.click(4, 1);
                        b.click(ms, 0);
                    }
                    s.step = BStep::Craft(1);
                    s.wait = b.tick + 6;
                }
                Some(false) => s.step = BStep::FurnaceLoad(0),
                None => {
                    if b.tick > s.wait + 60 {
                        s.step = BStep::FurnaceLoad(0);
                    }
                }
            },
            1 => {
                let result = b.menu.as_ref().and_then(|m| m.slots.first().copied()).unwrap_or_default();
                if result.id == sticks {
                    b.click(0, 0);
                    if let Some(e) = b.empty_slot().and_then(|e| b.menu_slot_of_inv(e)) {
                        b.click(e, 0);
                    }
                    s.step = BStep::Craft(2);
                    s.wait = b.tick + 6;
                } else if b.tick > s.wait + 40 {
                    b.st().crafts_failed.add(format!(
                        "crafting result slot holds {} after placing 2 planks",
                        if result.is_empty() { "nothing".into() } else { result.name().to_owned() }
                    ));
                    // take the planks back out of the grid
                    for g in [1usize, 4] {
                        b.click(g, 0);
                        if let Some(ms) = b.menu_slot_of_inv(s.slot_memo) {
                            b.click(ms, 0);
                        }
                    }
                    b.close_menu();
                    s.step = BStep::FurnaceLoad(0);
                }
            }
            _ => {
                b.close_menu();
                if b.count_item(sticks) >= s.count_before + 4 {
                    b.st().crafts_ok += 1;
                } else {
                    let n = b.count_item(sticks) - s.count_before;
                    b.st().crafts_failed.add(format!("expected 4 sticks, inventory gained {n}"));
                }
                s.step = BStep::FurnaceLoad(0);
                s.wait = b.tick + 4;
            }
        }
        s
    }

    fn furnace_load(&mut self, b: &mut Bot, mut s: BuildState, f: (i32, i32, i32), k: u8) -> BuildState {
        match k {
            0 => match self.menu_ready(b, f, "furnace", &mut s) {
                Some(true) => {
                    for (item, slot) in [("raw_iron", 0usize), ("coal", 1usize)] {
                        if let Some(inv) = b.find_slot(item_id(item))
                            && let Some(ms) = b.menu_slot_of_inv(inv)
                        {
                            b.click(ms, 0);
                            b.click(slot, 0);
                        }
                    }
                    s.step = BStep::FurnaceLoad(1);
                    s.wait = b.tick + 6;
                }
                Some(false) => s.step = BStep::Teardown,
                None => {
                    if b.tick > s.wait + 60 {
                        s.step = BStep::Teardown;
                    }
                }
            },
            _ => {
                if !b.carried.is_empty()
                    && let Some(e) = b.empty_slot().and_then(|e| b.menu_slot_of_inv(e))
                {
                    b.click(e, 0);
                }
                b.close_menu();
                s.furnace_loaded_at = b.tick;
                s.count_before = b.count_item(item_id("iron_ingot"));
                s.step = BStep::Wander;
            }
        }
        s
    }

    fn furnace_take(&mut self, b: &mut Bot, mut s: BuildState, f: (i32, i32, i32), k: u8) -> BuildState {
        match k {
            0 => match self.menu_ready(b, f, "furnace", &mut s) {
                Some(true) => {
                    let out = b.menu.as_ref().and_then(|m| m.slots.get(2).copied()).unwrap_or_default();
                    if !out.is_empty() {
                        b.click(2, 0);
                        if let Some(e) = b.empty_slot().and_then(|e| b.menu_slot_of_inv(e)) {
                            b.click(e, 0);
                        }
                    }
                    s.step = BStep::FurnaceTake(1);
                    s.wait = b.tick + 6;
                }
                Some(false) => s.step = BStep::Teardown,
                None => {
                    if b.tick > s.wait + 60 {
                        b.st().smelts_failed.add("furnace did not open");
                        s.step = BStep::Teardown;
                    }
                }
            },
            _ => {
                let progress = b.menu.as_ref().map(|m| format!("{:?}", m.data)).unwrap_or_default();
                b.close_menu();
                let gained = b.count_item(item_id("iron_ingot")) - s.count_before;
                if gained > 0 {
                    b.st().smelts_ok += gained as u64;
                } else {
                    b.st().smelts_failed.add(format!("no iron ingot after 85 s (furnace data {progress})"));
                }
                s.step = BStep::Teardown;
            }
        }
        s
    }

    // ---------------------------------------------------------------- fighter

    fn fight(&mut self, b: &mut Bot, mut next_summon: u64) -> Input {
        let Some(site) = self.site else {
            self.plan = Plan::Setup;
            return Input::default();
        };
        if b.count_item(item_id("iron_sword")) == 0 && !self.ensure_tool(b, "iron_sword") {
            // fight with fists meanwhile
        }
        if b.tick >= next_summon {
            let kinds = ["zombie", "zombie", "skeleton", "spider", "creeper", "zombie", "husk", "skeleton"];
            let n = b.rng.range(1, 3);
            for _ in 0..n {
                let k = kinds[b.rng.below(kinds.len() as u64) as usize];
                let a = b.rng.f() * std::f64::consts::TAU;
                let (x, z) = (site.0 + (a.cos() * 7.0) as i32, site.2 + (a.sin() * 7.0) as i32);
                if let Some((ty, ts)) = b.world.top(x, z)
                    && !ts.has_fluid()
                {
                    b.command(&format!("summon minecraft:{k} {x}.5 {} {z}.5", ty + 1));
                    b.st().mobs_summoned += 1;
                }
            }
            next_summon = b.tick + b.rng.range(500, 1100);
        }
        self.plan = Plan::Fight { next_summon };
        let p = b.pos();
        // stray too far: walk back
        let home = [site.0 as f64 + 0.5, site.1 as f64, site.2 as f64 + 0.5];
        if ((p[0] - home[0]).powi(2) + (p[2] - home[2]).powi(2)).sqrt() > 24.0 {
            if ((p[0] - home[0]).powi(2) + (p[2] - home[2]).powi(2)).sqrt() > 64.0 {
                self.site_requested_at = 0;
                self.plan = Plan::Setup;
                return Input::default();
            }
            return self.walk_to(b, home, true);
        }
        if let Some((id, tp, d)) = b.nearest_hostile(16.0) {
            select_item(b, item_id("iron_sword"));
            if d > 2.6 {
                let inp = self.walk_to(b, tp, d > 6.0);
                return inp;
            }
            b.look_at([tp[0], tp[1] + 1.0, tp[2]]);
            if b.tick - b.last_attack >= 13 {
                b.attack(id);
            }
            return Input::default();
        }
        // idle near the site
        let a = (b.tick / 100) as f64 * 1.7;
        let t = [home[0] + a.cos() * 3.0, home[1], home[2] + a.sin() * 3.0];
        let mut inp = self.walk_to(b, t, false);
        inp.forward = inp.forward.min(0.5);
        inp
    }

    // ---------------------------------------------------------------- redstoner

    fn redstone(
        &mut self,
        b: &mut Bot,
        mut built: bool,
        base: (i32, i32, i32),
        mut next_action: u64,
        mut lever_next: bool,
        mut check: Option<(u64, u8)>,
    ) -> Input {
        let (x0, y0, z0) = base;
        let lever = (x0 + 2, y0, z0);
        let lamp = (x0 + 11, y0, z0);
        let button = (x0 + 2, y0, z0 + 3);
        let piston = (x0 + 6, y0, z0 + 3);
        if !built {
            let cmds = [
                format!("fill {} {} {} {} {} {} minecraft:stone", x0, y0 - 1, z0 - 1, x0 + 12, y0 - 1, z0 + 4),
                format!("fill {} {} {} {} {} {} minecraft:air", x0, y0, z0 - 1, x0 + 12, y0 + 2, z0 + 4),
                format!("setblock {} {} {} minecraft:lever[face=floor,facing=east]", lever.0, lever.1, lever.2),
                format!("fill {} {} {} {} {} {} minecraft:redstone_wire", x0 + 3, y0, z0, x0 + 10, y0, z0),
                format!("setblock {} {} {} minecraft:redstone_lamp", lamp.0, lamp.1, lamp.2),
                format!("setblock {} {} {} minecraft:stone_button[face=floor,facing=east]", button.0, button.1, button.2),
                format!("fill {} {} {} {} {} {} minecraft:redstone_wire", x0 + 3, y0, z0 + 3, x0 + 5, y0, z0 + 3),
                format!("setblock {} {} {} minecraft:piston[facing=east]", piston.0, piston.1, piston.2),
                format!("setblock {} {} {} minecraft:oak_planks", x0 + 7, y0, z0 + 3),
            ];
            for c in cmds {
                b.command(&c);
            }
            built = true;
            next_action = b.tick + 60;
            b.st().bump("contraptions_built", 1);
        }
        // stand between lever and button
        let stand = [x0 as f64 + 1.5, y0 as f64, z0 as f64 + 1.5];
        let p = b.pos();
        let mut inp = Input::default();
        if ((p[0] - stand[0]).powi(2) + (p[2] - stand[2]).powi(2)).sqrt() > 0.5 {
            inp = self.walk_to(b, stand, false);
            if self.stuck >= 6 {
                self.stuck = 0;
                b.command(&format!("tp @s {}.5 {} {}.5", x0 + 1, y0, z0 + 1));
            }
        } else if let Some((at, what)) = check {
            if b.tick >= at {
                if what == 0 {
                    let lv = b.exact(lever).and_then(|s| s.get("powered").map(|v| v == "true"));
                    let lp = b.exact(lamp).and_then(|s| s.get("lit").map(|v| v == "true"));
                    if lv.is_some() && lv == lp {
                        b.st().bump("lamp_follows_lever", 1);
                    } else {
                        b.st().bump("lamp_mismatch", 1);
                    }
                } else {
                    let ext = b.exact(piston).and_then(|s| s.get("extended").map(|v| v == "true"));
                    b.st().bump(if ext == Some(true) { "piston_extended_on_button" } else { "piston_not_extended" }, 1);
                }
                check = None;
            }
        } else if b.tick >= next_action {
            if lever_next {
                if b.exact(lever).is_some_and(|s| s.block().name() == "minecraft:lever") {
                    b.toggle(lever);
                    check = Some((b.tick + 6, 0));
                } else {
                    built = false;
                }
            } else if b.exact(button).is_some_and(|s| s.block().name() == "minecraft:stone_button") {
                b.toggle(button);
                check = Some((b.tick + 5, 1));
            } else {
                built = false;
            }
            lever_next = !lever_next;
            next_action = b.tick + b.rng.range(40, 120);
        }
        self.plan = Plan::Red { built, base, next_action, lever_next, check };
        inp
    }

    // ---------------------------------------------------------------- chatter / churn

    fn chatter(&mut self, b: &mut Bot, mut next: u64, mut heading: f32, mut until_turn: u64) -> Input {
        if b.tick >= next {
            let peer = if b.cfg.peers.is_empty() {
                b.cfg.name.clone()
            } else {
                b.cfg.peers[b.rng.below(b.cfg.peers.len() as u64) as usize].clone()
            };
            let phrase = PHRASES[b.rng.below(PHRASES.len() as u64) as usize];
            if self.kind == Kind::Churn || b.rng.chance(0.45) {
                b.chat(phrase);
            } else {
                let cmd = match b.rng.below(9) {
                    // 26.3: time is clock based (`time query daytime` is an error in vanilla too)
                    0 => "time query time".to_owned(),
                    1 => "list".to_owned(),
                    2 => format!("msg {peer} {phrase}"),
                    3 => "give @s minecraft:bread 1".to_owned(),
                    4 => format!("tp @s {peer}"),
                    5 => format!("me {phrase}"),
                    6 => "seed".to_owned(),
                    7 => "help".to_owned(),
                    _ => "time query gametime".to_owned(),
                };
                if cmd.starts_with("tp ") && peer == b.cfg.name {
                    b.command("list");
                } else {
                    b.command(&cmd);
                }
            }
            next = b.tick + b.rng.range(160, 500);
        }
        // stroll around spawn
        if let Some((sx, _, sz)) = b.spawn {
            let p = b.pos();
            if ((p[0] - sx as f64).powi(2) + (p[2] - sz as f64).powi(2)).sqrt() > 24.0 && b.tick >= until_turn {
                heading = physics::yaw_to(p, [sx as f64, p[1], sz as f64]);
                until_turn = b.tick + 100;
            }
        }
        if b.tick >= until_turn || b.body.horizontal_collision && b.rng.chance(0.1) {
            heading = b.rng.below(360) as f32;
            until_turn = b.tick + b.rng.range(60, 300);
        }
        self.plan = Plan::Chat { next, heading, until_turn };
        b.body.yaw = heading;
        let walking = !(b.tick / 100).is_multiple_of(3);
        let jump = b.body.horizontal_collision && b.body.on_ground || b.body.in_water;
        Input { forward: if walking { 1.0 } else { 0.0 }, jump, ..Default::default() }
    }

    fn idle(&mut self, b: &mut Bot, mut next_look: u64) -> Input {
        let mut inp = Input::default();
        if b.tick >= next_look {
            b.body.yaw = b.rng.below(360) as f32;
            b.body.pitch = b.rng.below(60) as f32 - 30.0;
            if b.rng.chance(0.2) {
                inp.jump = true;
            }
            next_look = b.tick + b.rng.range(600, 1200);
        }
        if b.body.in_water {
            inp.jump = true;
        }
        self.plan = Plan::Idle { next_look };
        inp
    }
}

/// Nominal site of persona (kind, index) around the world spawn.
pub fn nominal_site_of(kind: Kind, index: u32, spawn: (i32, i32, i32)) -> Option<(i32, i32)> {
    let (sx, _, sz) = spawn;
    let k = Kind::ALL.iter().position(|x| *x == kind).unwrap_or(0) as f64;
    let i = index as f64;
    let (rmin, rmax) = match kind {
        Kind::Miner => (40.0, 72.0),
        Kind::Builder => (24.0, 64.0),
        Kind::Fighter => (28.0, 56.0),
        Kind::Redstoner => (16.0, 40.0),
        _ => return Some((sx, sz)),
    };
    let a = (k * 1.3 + i * 2.399_963) % std::f64::consts::TAU;
    let r = rmin + (i * 7.0) % (rmax - rmin);
    Some((sx + (a.cos() * r) as i32, sz + (a.sin() * r) as i32))
}

/// A walkable surface cell: solid, not fluid/leaves, two free blocks above. With `flat`, the
/// 7×7 area around is level (±1, solid) for a hut or a contraption. Returns the feet y.
fn good_ground(w: &ClientWorld, x: i32, z: i32, flat: bool) -> Option<i32> {
    let (ty, ts) = w.top(x, z)?;
    let ok_top = |s: BlockState| {
        !s.has_fluid() && !s.collision_shapes().is_empty() && !w.in_tag("minecraft:leaves", s) && !w.in_tag("minecraft:logs", s)
    };
    if !ok_top(ts) {
        return None;
    }
    if !w.has_full(x >> 4, z >> 4) {
        return None;
    }
    for k in 1..=2 {
        if !w.exact(x, ty + k, z).is_some_and(|s| s.collision_shapes().is_empty() && !s.has_fluid()) {
            return None;
        }
    }
    if flat {
        // hut ring (±2) and the station row at +4: level within one block, solid, dry
        let cells = (-2..=2).flat_map(|dx| (-2..=2).map(move |dz| (dx, dz))).chain((-1..=1).map(|dz| (4, dz)));
        for (dx, dz) in cells {
            let (t2, s2) = w.top(x + dx, z + dz)?;
            if (t2 - ty).abs() > 1 || !ok_top(s2) {
                return None;
            }
        }
    }
    Some(ty + 1)
}

/// Cells of a 5×5 hut ring (3 high) around `c`, bottom layer first; cells already solid are kept.
fn hut_plan(b: &Bot, c: (i32, i32, i32)) -> Vec<(i32, i32, i32)> {
    let (cx, y0, cz) = c;
    let mut ring = Vec::new();
    for dx in -2i32..=2 {
        for dz in -2i32..=2 {
            if dx.abs() == 2 || dz.abs() == 2 {
                ring.push((dx, dz));
            }
        }
    }
    let mut q = Vec::new();
    for layer in 0..3 {
        for &(dx, dz) in &ring {
            let cell = (cx + dx, y0 + layer, cz + dz);
            if layer == 0 {
                // fill a missing support first
                let below = (cell.0, cell.1 - 1, cell.2);
                if b.exact(below).is_some_and(|s| s.collision_shapes().is_empty())
                    && b.exact((below.0, below.1 - 1, below.2)).is_some_and(|s| !s.collision_shapes().is_empty())
                {
                    q.push(below);
                }
            }
            q.push(cell);
        }
    }
    let _ = offset;
    q
}
