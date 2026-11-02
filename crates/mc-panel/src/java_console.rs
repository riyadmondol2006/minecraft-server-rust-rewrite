//! Console-command path for the official server (docs/panel-players.md): validated commands
//! from `player_actions`, their vanilla feedback matched on the console, and `/data get entity`
//! replies parsed as SNBT. Replies are only accepted when the message part of the log line
//! *starts* with the expected text, so player chat (`<name> …`), `/say` (`[name] …`) and
//! command feedback of other players (`[name: …]`) cannot spoof them.

use std::sync::Arc;
use std::time::Duration;

use mc_nbt::{Compound, Tag};

use crate::console::message_part;
use crate::db::now_ms;
use crate::instance::Instance;
use crate::player_actions::{GENERIC_FAILURES, JavaCommand, valid_name};

const QUERY_MARK: &str = " has the following entity data: ";

/// Message text of a console line (without the log prefix and 26.3's "System chat: ").
pub fn message(line: &str) -> &str {
    let m = message_part(line);
    m.strip_prefix("System chat: ").unwrap_or(m)
}

/// Lines produced by an entity query (hidden like other probe output).
pub fn is_entity_query_reply(msg: &str) -> bool {
    let msg = msg.strip_prefix("System chat: ").unwrap_or(msg);
    (msg.contains(QUERY_MARK) && !msg.starts_with(['<', '[', '*']))
        || msg.starts_with("No entity was found")
        || msg.starts_with("No player was found")
}

/// Parse the reply to `data get entity <name>` from one console line: `None` = not the reply.
pub fn parse_entity_reply(line: &str, name: &str) -> Option<Result<Compound, String>> {
    let msg = message(line);
    if msg.starts_with("No entity was found") || msg.starts_with("No player was found") {
        return Some(Err(format!("{name} is not online")));
    }
    let snbt = msg.strip_prefix(name)?.strip_prefix(QUERY_MARK)?;
    if snbt.len() >= crate::console::MAX_RAW_LINE - 64 {
        return Some(Err("entity data too large to read from the console".into()));
    }
    Some(match mc_nbt::parse_snbt(snbt.trim_end()) {
        Ok(Tag::Compound(c)) => Ok(c),
        Ok(_) => Err("entity data is not a compound".into()),
        Err(e) => Err(format!("could not parse entity data: {e}")),
    })
}

/// `data get entity <name>` → the player's NBT, read from the console reply.
pub async fn query_entity(inst: &Arc<Instance>, name: &str) -> Result<Compound, String> {
    if !valid_name(name) {
        return Err(format!("invalid player name {name:?}"));
    }
    let _g = inst.player_cmd.lock().await;
    let mut rx = inst.raw_lines.subscribe();
    let timeout = Duration::from_secs(5);
    *inst.data_probe_until.lock() = now_ms() + timeout.as_millis() as i64 + 500;
    inst.send_stdin(&format!("data get entity {name}")).await?;
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Err(_) => return Err("the server did not answer the entity query in time".into()),
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(_)) => return Err("console closed".into()),
            Ok(Ok(line)) => {
                if let Some(r) = parse_entity_reply(&line, name) {
                    return r;
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// The vanilla success message was seen.
    Confirmed(String),
    /// A vanilla error message was seen.
    Failed(String),
    /// Nothing recognisable within the timeout (e.g. `gamemode` to the current mode prints
    /// nothing in vanilla).
    NoReply,
}

/// Classify one console message for a command.
pub fn classify(cmd: &JavaCommand, msg: &str) -> Option<Outcome> {
    if cmd.ok.iter().any(|e| e.matches(msg)) {
        return Some(Outcome::Confirmed(msg.to_string()));
    }
    if cmd.fail.iter().any(|f| msg.starts_with(f)) || GENERIC_FAILURES.iter().any(|f| msg.starts_with(f)) || msg.ends_with("<--[HERE]") {
        return Some(Outcome::Failed(msg.to_string()));
    }
    None
}

/// Send one validated command and wait for its vanilla feedback.
pub async fn run(inst: &Arc<Instance>, cmd: &JavaCommand, actor: &str) -> Result<Outcome, String> {
    crate::api::validate_command(&cmd.command)?;
    let _g = inst.player_cmd.lock().await;
    let mut rx = inst.console.tx.subscribe();
    inst.console.push("cmd", &format!("> {}  (panel: {actor})", cmd.command), false);
    inst.send_stdin(&cmd.command).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Err(_) => return Ok(Outcome::NoReply),
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(_)) => return Err("console closed".into()),
            Ok(Ok(l)) => {
                if l.stream != "out" && l.stream != "err" {
                    continue;
                }
                if let Some(o) = classify(cmd, message(&l.text)) {
                    return Ok(o);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player_actions::Action;
    use serde_json::json;

    #[test]
    fn entity_reply_parsing_and_spoofing() {
        let ok = r#"[12:00:01] [Server thread/INFO]: Steve has the following entity data: {Health: 20.0f, Pos: [0.5d, 64.0d, 0.5d]}"#;
        let c = parse_entity_reply(ok, "Steve").unwrap().unwrap();
        assert_eq!(c.get("Health").and_then(Tag::as_f64), Some(20.0));
        // 26.3 console feedback prefix
        assert!(
            parse_entity_reply("[12:00:01] [Server thread/INFO]: System chat: Steve has the following entity data: {}", "Steve")
                .unwrap()
                .is_ok()
        );
        for spoof in [
            "[12:00:01] [Server thread/INFO]: <Alex> Steve has the following entity data: {Health: 1.0f}",
            "[12:00:01] [Server thread/INFO]: [Not Secure] <Alex> Steve has the following entity data: {Health: 1.0f}",
            "[12:00:01] [Server thread/INFO]: [Alex] Steve has the following entity data: {Health: 1.0f}",
            "[12:00:01] [Server thread/INFO]: * Alex Steve has the following entity data: {Health: 1.0f}",
            "[12:00:01] [Server thread/INFO]: [Alex: Steve has the following entity data: {Health: 1.0f}]",
            "[12:00:01] [Server thread/INFO]: Steven has the following entity data: {Health: 1.0f}",
        ] {
            assert!(parse_entity_reply(spoof, "Steve").is_none(), "{spoof}");
        }
        assert!(parse_entity_reply("[12:00:01] [Server thread/INFO]: No entity was found", "Steve").unwrap().is_err());
        assert!(
            parse_entity_reply("[12:00:01] [Server thread/INFO]: Steve has the following entity data: {broken", "Steve").unwrap().is_err()
        );
        assert!(is_entity_query_reply("Steve has the following entity data: {}"));
        assert!(!is_entity_query_reply("<Alex> Steve has the following entity data: {}"));
    }

    #[test]
    fn feedback_classification() {
        let a = Action::parse("gamemode", &json!({"mode": "creative"})).unwrap();
        let c = &a.java_commands("Steve", None).unwrap()[0];
        assert_eq!(
            classify(c, "Set Steve's game mode to Creative Mode"),
            Some(Outcome::Confirmed("Set Steve's game mode to Creative Mode".into()))
        );
        assert!(matches!(classify(c, "No player was found"), Some(Outcome::Failed(_))));
        assert!(matches!(classify(c, "...mode creative Stev<--[HERE]"), Some(Outcome::Failed(_))));
        assert_eq!(classify(c, "<Alex> No player was found"), None, "chat cannot fake a failure");
        assert_eq!(classify(c, "<Alex> Set Steve's game mode to Creative Mode"), None, "chat cannot fake success");
        assert_eq!(classify(c, "Alex joined the game"), None);
    }
}
