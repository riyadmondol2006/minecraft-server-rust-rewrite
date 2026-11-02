//! Tab completion (vanilla `ServerGamePacketListenerImpl.handleCustomCommandSuggestions` →
//! Brigadier `getCompletionSuggestions`): literal children and the argument types whose values
//! the server knows (players, objectives, teams, ids).
//!
//! OWNERSHIP: agent C.

use mc_protocol::packets::play;

use super::source::CmdSource;
use super::tree::{self, nodes};
use crate::game::Game;

/// Brigadier `SuggestionContext` for `cursor`: (parent node, start of the text being completed).
fn suggestion_context(p: &tree::Parse, cursor: usize) -> (usize, usize) {
    let mut ctx = &p.context;
    while let Some(c) = &ctx.child {
        ctx = c;
    }
    let mut parent = ctx.root;
    let mut start = ctx.start;
    for &(node, a, b) in &ctx.nodes {
        if b < cursor {
            parent = node;
            start = b + 1;
        } else if a <= cursor {
            return (parent, a);
        }
    }
    (parent, start.min(cursor))
}

fn matches(candidate: &str, remaining: &str) -> bool {
    let r = remaining.to_lowercase();
    let c = candidate.to_lowercase();
    // vanilla SharedSuggestionProvider.matchesSubStr: at the start or after '_' / ':' / '/' / '.'
    if c.starts_with(&r) {
        return true;
    }
    c.char_indices().any(|(i, ch)| matches!(ch, '_' | ':' | '/' | '.') && c[i + 1..].starts_with(&r))
}

fn resource(ids: impl Iterator<Item = String>, remaining: &str, out: &mut Vec<String>) {
    for id in ids {
        let short = id.strip_prefix("minecraft:").unwrap_or(&id);
        if matches(&id, remaining) || matches(short, remaining) {
            out.push(id);
        }
    }
}

/// Candidate completions for the argument/literal node `child` with typed text `remaining`.
fn candidates(g: &Game, child: usize, remaining: &str, src: &CmdSource, out: &mut Vec<String>) {
    let n = &nodes()[child];
    if n.kind == 1 {
        if n.name.starts_with(&remaining.to_lowercase()) {
            out.push(n.name.to_owned());
        }
        return;
    }
    let names = || g.players.iter().map(|p| p.profile.name.clone());
    match n.parser {
        "minecraft:entity" | "minecraft:game_profile" | "minecraft:score_holder" => {
            if src.allow_selectors() && (remaining.is_empty() || remaining.starts_with('@')) {
                for sel in ["@a", "@e", "@n", "@p", "@r", "@s"] {
                    if sel.starts_with(remaining) {
                        out.push(sel.into());
                    }
                }
            }
            out.extend(names().filter(|p| p.to_lowercase().starts_with(&remaining.to_lowercase())));
        }
        "minecraft:objective" => out.extend(
            super::scoreboard::with(|sb| sb.objectives.iter().map(|o| o.name.clone()).collect::<Vec<_>>())
                .into_iter()
                .filter(|o| o.starts_with(remaining)),
        ),
        "minecraft:team" => out.extend(
            super::scoreboard::with(|sb| sb.teams.iter().map(|o| o.name.clone()).collect::<Vec<_>>())
                .into_iter()
                .filter(|o| o.starts_with(remaining)),
        ),
        "minecraft:item_stack" | "minecraft:item_predicate" if !remaining.contains('[') => {
            resource(mc_data::registries::ITEM.entries.iter().map(|s| s.to_string()), remaining, out)
        }
        "minecraft:block_state" | "minecraft:block_predicate" if !remaining.contains('[') => {
            resource(mc_data::registries::BLOCK.entries.iter().map(|s| s.to_string()), remaining, out)
        }
        "minecraft:loot_table" => resource(crate::item::resources::get().loot.tables.keys().cloned(), remaining, out),
        "minecraft:loot_predicate" => resource(crate::item::resources::get().loot.predicates.keys().cloned(), remaining, out),
        "minecraft:loot_modifier" => resource(crate::item::resources::get().loot.modifiers.keys().cloned(), remaining, out),
        "minecraft:dimension" => resource(g.levels.iter().map(|l| l.name.clone()), remaining, out),
        "minecraft:gamemode" => out
            .extend(["survival", "creative", "adventure", "spectator"].iter().filter(|m| m.starts_with(remaining)).map(|m| m.to_string())),
        "brigadier:bool" => out.extend(["true", "false"].iter().filter(|m| m.starts_with(remaining)).map(|m| m.to_string())),
        "minecraft:entity_anchor" => out.extend(["eyes", "feet"].iter().filter(|m| m.starts_with(remaining)).map(|m| m.to_string())),
        "minecraft:resource" | "minecraft:resource_key" | "minecraft:resource_or_tag" | "minecraft:resource_or_tag_key" => {
            let reg = tree::props(child).get("registry").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(r) = mc_data::registry::by_name(reg) {
                resource(r.entries.iter().map(|s| s.to_string()), remaining, out);
            } else if let Some(v) = crate::item::resources::get().registry_names.get(reg) {
                resource(v.iter().cloned(), remaining, out);
            }
        }
        _ => {}
    }
}

/// Completions for `text` (the client's input before the cursor, without the leading '/').
pub fn complete(g: &Game, src: &CmdSource, text: &str) -> (usize, Vec<String>) {
    let p = tree::parse(text, src);
    let cursor = text.chars().count();
    let (parent, start) = suggestion_context(&p, cursor);
    let remaining: String = text.chars().skip(start).collect();
    let mut out = Vec::new();
    for c in nodes()[parent].children.iter().map(|c| *c as usize) {
        if tree::can_use(c, src) {
            candidates(g, c, &remaining, src, &mut out);
        }
    }
    // Brigadier Suggestions.create: deduplicated, sorted case-insensitively
    out.sort_by_key(|a| a.to_lowercase());
    out.dedup();
    (start, out)
}

/// vanilla `handleCustomCommandSuggestions` (input limited to 2048 chars by the client packet
/// checks; longer requests are ignored like vanilla's `ServerboundCommandSuggestionPacket` size).
pub fn handle(g: &mut Game, i: usize, id: i32, command: &str) {
    if command.len() > 2048 {
        return;
    }
    let text = command.strip_prefix('/').unwrap_or(command);
    let src = CmdSource::player(g, i);
    let (start, list) = complete(g, &src, text);
    let offset = (command.len() - text.len()) as i32;
    let length = text.chars().count() as i32 - start as i32;
    let suggestions = list.into_iter().map(|s| play::Suggestion { text: s, tooltip: None }).collect();
    g.players[i].send(&play::CommandSuggestions { id, start: start as i32 + offset, length, suggestions });
}
