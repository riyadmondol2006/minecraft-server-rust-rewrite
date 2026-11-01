//! Grammar and permissions of `/skin`.
//!
//! ```text
//! /skin set <provider> <argument> [targets]            mojang <name> | ely.by <name> | collection <seed|name>
//! /skin set web [classic|slim] <url> [targets]         (variant before or after the URL)
//! /skin clear [targets]
//! /skin reset [targets]
//! /skin refresh
//! /skin config reload                                  (permission level 4)
//! ```
//!
//! The parser is pure: the server resolves `targets` (selector / name / UUID), checks
//! the sender with [`SkinCommand::authorize`], and performs the action.

use serde::{Deserialize, Serialize};

use crate::config::{CommandConfig, MAX_PERMISSION_LEVEL};
use crate::provider::{ParameterType, ProviderRegistry};
use crate::value::{SkinContext, SkinVariant};

/// A parsed `/skin` invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SkinCommand {
    Set {
        provider: String,
        argument: String,
        variant: Option<SkinVariant>,
        /// Raw `targets` argument (selector, name or UUID), `None` = the sender.
        targets: Option<String>,
    },
    Clear { targets: Option<String> },
    Reset { targets: Option<String> },
    Refresh,
    ConfigReload,
}

impl SkinCommand {
    /// The provider context for `set` / `clear`.
    pub fn context(&self) -> Option<SkinContext> {
        match self {
            SkinCommand::Set { provider, argument, variant, .. } => {
                Some(SkinContext::new(provider.clone(), Some(argument.clone()), *variant))
            }
            SkinCommand::Clear { .. } => Some(SkinContext::empty()),
            _ => None,
        }
    }

    /// Raw targets argument, if the command carries one.
    pub fn targets(&self) -> Option<&str> {
        match self {
            SkinCommand::Set { targets, .. } | SkinCommand::Clear { targets } | SkinCommand::Reset { targets } => {
                targets.as_deref()
            }
            _ => None,
        }
    }

    /// Permission requirements for this command.
    pub fn requirement(&self, cfg: &CommandConfig) -> Requirement {
        match self {
            SkinCommand::ConfigReload => Requirement { needs_command_enabled: false, level: MAX_PERMISSION_LEVEL, targets_level: None },
            _ => Requirement {
                needs_command_enabled: true,
                level: cfg.permission_level,
                targets_level: self.targets().map(|_| cfg.targets_permission_level),
            },
        }
    }

    /// Check a sender (`source_level` 0-4, vanilla permission level).
    pub fn authorize(&self, cfg: &CommandConfig, source_level: i32) -> Result<(), CommandError> {
        let req = self.requirement(cfg);
        if req.needs_command_enabled && !cfg.enabled {
            return Err(CommandError::Disabled);
        }
        if source_level < req.level {
            return Err(CommandError::Permission { needed: req.level });
        }
        if let Some(t) = req.targets_level
            && source_level < t
        {
            return Err(CommandError::TargetsPermission { needed: t });
        }
        Ok(())
    }
}

/// What a command needs from its sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Requirement {
    /// `command.enabled` must be true.
    pub needs_command_enabled: bool,
    /// Minimum permission level (0-4).
    pub level: i32,
    /// Minimum level for the `targets` argument, when one was given.
    pub targets_level: Option<i32>,
}

/// Whether `/skin` is visible at all for a sender (`requires(canUseSkinCommand || canUseConfigCommand)`).
pub fn command_visible(cfg: &CommandConfig, source_level: i32) -> bool {
    (cfg.enabled && source_level >= cfg.permission_level) || source_level >= MAX_PERMISSION_LEVEL
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommandError {
    #[error("the /skin command is disabled")]
    Disabled,
    #[error("you need permission level {needed} to use this command")]
    Permission { needed: i32 },
    #[error("you need permission level {needed} to target other players")]
    TargetsPermission { needed: i32 },
}

/// Why a command line could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("usage: {0}")]
    Usage(String),
    #[error("unknown sub-command '{0}'")]
    UnknownSubcommand(String),
    #[error("unknown skin provider '{0}' (available: {1})")]
    UnknownProvider(String, String),
    #[error("missing <{0}>")]
    MissingArgument(String),
    #[error("unexpected extra argument '{0}'")]
    TooManyArguments(String),
    #[error("unclosed quote")]
    UnclosedQuote,
}

/// What the parser needs to know about a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSyntax {
    pub name: String,
    pub parameter: ParameterType,
    pub argument_name: String,
    pub has_variant: bool,
}

/// The providers offered by `/skin set` (public ones only).
#[derive(Debug, Clone, Default)]
pub struct CommandSyntax {
    pub providers: Vec<ProviderSyntax>,
}

impl CommandSyntax {
    pub fn from_registry(reg: &ProviderRegistry) -> Self {
        let providers = reg
            .public_names()
            .into_iter()
            .filter_map(|n| {
                let p = reg.get(&n)?;
                Some(ProviderSyntax {
                    name: n,
                    parameter: p.parameter_type(),
                    argument_name: p.argument_name().to_owned(),
                    has_variant: p.has_variant_support(),
                })
            })
            .collect();
        Self { providers }
    }

    fn find(&self, name: &str) -> Option<&ProviderSyntax> {
        self.providers.iter().find(|p| p.name == name)
    }

    fn names(&self) -> String {
        self.providers.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
    }
}

const USAGE: &str = "/skin <set|clear|reset|refresh|config> ...";

/// Split a command line into words; `"double"` and `'single'` quotes group words
/// (Brigadier `StringArgumentType.string()` rules, with `\"`, `\'` and `\\` escapes).
pub fn tokenize(input: &str) -> Result<Vec<String>, ParseError> {
    let mut out = Vec::new();
    let mut chars = input.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut tok = String::new();
        if c == '"' || c == '\'' {
            let quote = c;
            chars.next();
            let mut closed = false;
            while let Some(c) = chars.next() {
                match c {
                    '\\' => match chars.peek() {
                        Some(&n) if n == quote || n == '\\' => {
                            tok.push(n);
                            chars.next();
                        }
                        _ => tok.push('\\'),
                    },
                    c if c == quote => {
                        closed = true;
                        break;
                    }
                    c => tok.push(c),
                }
            }
            if !closed {
                return Err(ParseError::UnclosedQuote);
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                tok.push(c);
                chars.next();
            }
        }
        out.push(tok);
    }
    Ok(out)
}

/// Parse a `/skin` command line (a leading `/skin` or `skin` is optional).
pub fn parse(input: &str, syntax: &CommandSyntax) -> Result<SkinCommand, ParseError> {
    let mut toks = tokenize(input)?;
    if toks.first().map(|t| t.trim_start_matches('/')) == Some("skin") {
        toks.remove(0);
    }
    let mut it = toks.into_iter();
    let sub = it.next().ok_or_else(|| ParseError::Usage(USAGE.into()))?;
    let rest: Vec<String> = it.collect();
    match sub.as_str() {
        "set" => parse_set(rest, syntax),
        "clear" => Ok(SkinCommand::Clear { targets: only_targets(rest)? }),
        "reset" => Ok(SkinCommand::Reset { targets: only_targets(rest)? }),
        "refresh" => match rest.into_iter().next() {
            Some(extra) => Err(ParseError::TooManyArguments(extra)),
            None => Ok(SkinCommand::Refresh),
        },
        "config" => match rest.as_slice() {
            [] => Err(ParseError::Usage("/skin config reload".into())),
            [s] if s == "reload" => Ok(SkinCommand::ConfigReload),
            [s, ..] if s != "reload" => Err(ParseError::UnknownSubcommand(format!("config {s}"))),
            [_, extra, ..] => Err(ParseError::TooManyArguments(extra.clone())),
            [_] => unreachable!("covered by the `reload` arm"),
        },
        other => Err(ParseError::UnknownSubcommand(other.to_owned())),
    }
}

fn only_targets(rest: Vec<String>) -> Result<Option<String>, ParseError> {
    let mut it = rest.into_iter();
    let targets = it.next();
    match it.next() {
        Some(extra) => Err(ParseError::TooManyArguments(extra)),
        None => Ok(targets),
    }
}

fn parse_set(rest: Vec<String>, syntax: &CommandSyntax) -> Result<SkinCommand, ParseError> {
    let mut it = rest.into_iter().peekable();
    let provider_name = it.next().ok_or_else(|| ParseError::Usage(format!("/skin set <{}> ...", syntax.names())))?;
    let provider = syntax
        .find(&provider_name)
        .ok_or_else(|| ParseError::UnknownProvider(provider_name.clone(), syntax.names()))?;
    let mut variant = None;
    if provider.has_variant {
        // `set web slim <url>`: the variant literal may come first (the mod's grammar).
        if let Some(v) = it.peek().and_then(|t| SkinVariant::parse(t)) {
            variant = Some(v);
            it.next();
        }
    }
    let argument = it.next().ok_or_else(|| ParseError::MissingArgument(provider.argument_name.clone()))?;
    if provider.has_variant && variant.is_none() {
        // ...or follow it: `set web <url> slim`.
        if let Some(v) = it.peek().and_then(|t| SkinVariant::parse(t)) {
            variant = Some(v);
            it.next();
        }
    }
    let targets = it.next();
    if let Some(extra) = it.next() {
        return Err(ParseError::TooManyArguments(extra));
    }
    Ok(SkinCommand::Set { provider: provider.name.clone(), argument, variant, targets })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syntax() -> CommandSyntax {
        let p = |name: &str, parameter, arg: &str, has_variant| ProviderSyntax {
            name: name.into(),
            parameter,
            argument_name: arg.into(),
            has_variant,
        };
        CommandSyntax {
            providers: vec![
                p("mojang", ParameterType::Username, "username", false),
                p("web", ParameterType::Url, "url", true),
                p("collection", ParameterType::Username, "seed", false),
            ],
        }
    }

    fn set(provider: &str, arg: &str, variant: Option<SkinVariant>, targets: Option<&str>) -> SkinCommand {
        SkinCommand::Set { provider: provider.into(), argument: arg.into(), variant, targets: targets.map(Into::into) }
    }

    #[test]
    fn parses_set_variants() {
        let s = syntax();
        assert_eq!(parse("set mojang Notch", &s).unwrap(), set("mojang", "Notch", None, None));
        assert_eq!(parse("/skin set mojang Notch @a", &s).unwrap(), set("mojang", "Notch", None, Some("@a")));
        assert_eq!(parse("skin set collection seed42", &s).unwrap(), set("collection", "seed42", None, None));
        // web: variant before or after the url, with optional targets
        let url = "https://example.com/a.png";
        assert_eq!(parse(&format!("set web {url}"), &s).unwrap(), set("web", url, None, None));
        assert_eq!(parse(&format!("set web slim {url}"), &s).unwrap(), set("web", url, Some(SkinVariant::Slim), None));
        assert_eq!(parse(&format!("set web {url} classic"), &s).unwrap(), set("web", url, Some(SkinVariant::Classic), None));
        assert_eq!(parse(&format!("set web SLIM {url} Steve"), &s).unwrap(), set("web", url, Some(SkinVariant::Slim), Some("Steve")));
        assert_eq!(parse(&format!("set web {url} slim Steve"), &s).unwrap(), set("web", url, Some(SkinVariant::Slim), Some("Steve")));
        assert_eq!(parse(&format!("set web {url} Steve"), &s).unwrap(), set("web", url, None, Some("Steve")));
    }

    #[test]
    fn parses_other_subcommands() {
        let s = syntax();
        assert_eq!(parse("clear", &s).unwrap(), SkinCommand::Clear { targets: None });
        assert_eq!(parse("clear Steve", &s).unwrap(), SkinCommand::Clear { targets: Some("Steve".into()) });
        assert_eq!(parse("reset @e[type=player]", &s).unwrap(), SkinCommand::Reset { targets: Some("@e[type=player]".into()) });
        assert_eq!(parse("refresh", &s).unwrap(), SkinCommand::Refresh);
        assert_eq!(parse("config reload", &s).unwrap(), SkinCommand::ConfigReload);
    }

    #[test]
    fn quoting() {
        let s = syntax();
        assert_eq!(parse(r#"set collection "my seed" "Some Name""#, &s).unwrap(), set("collection", "my seed", None, Some("Some Name")));
        assert_eq!(tokenize(r#"a 'b c' "d \" e" f\g"#).unwrap(), vec!["a", "b c", "d \" e", r"f\g"]);
        assert_eq!(tokenize(r#"set "oops"#), Err(ParseError::UnclosedQuote));
        assert_eq!(tokenize("  ").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn errors() {
        let s = syntax();
        assert!(matches!(parse("", &s), Err(ParseError::Usage(_))));
        assert!(matches!(parse("skin", &s), Err(ParseError::Usage(_))));
        assert!(matches!(parse("frobnicate", &s), Err(ParseError::UnknownSubcommand(_))));
        assert!(matches!(parse("set", &s), Err(ParseError::Usage(_))));
        assert!(matches!(parse("set ely.by Notch", &s), Err(ParseError::UnknownProvider(n, _)) if n == "ely.by"));
        assert!(matches!(parse("set mojang", &s), Err(ParseError::MissingArgument(a)) if a == "username"));
        assert!(matches!(parse("set web", &s), Err(ParseError::MissingArgument(a)) if a == "url"));
        assert!(matches!(parse("set web slim", &s), Err(ParseError::MissingArgument(_))));
        assert!(matches!(parse("set mojang a b c", &s), Err(ParseError::TooManyArguments(x)) if x == "c"));
        assert!(matches!(parse("clear a b", &s), Err(ParseError::TooManyArguments(_))));
        assert!(matches!(parse("refresh now", &s), Err(ParseError::TooManyArguments(_))));
        assert!(matches!(parse("config", &s), Err(ParseError::Usage(_))));
        assert!(matches!(parse("config reboot", &s), Err(ParseError::UnknownSubcommand(_))));
        assert!(matches!(parse("config reload now", &s), Err(ParseError::TooManyArguments(_))));
    }

    #[test]
    fn context_of_commands() {
        let c = set("web", "u", Some(SkinVariant::Slim), None);
        assert_eq!(c.context(), Some(SkinContext::new("web", Some("u".into()), Some(SkinVariant::Slim))));
        assert_eq!(SkinCommand::Clear { targets: None }.context(), Some(SkinContext::empty()));
        assert_eq!(SkinCommand::Refresh.context(), None);
    }

    #[test]
    fn permissions_follow_the_mod() {
        let cfg = CommandConfig::default(); // level 0, targets level 2
        let own = set("mojang", "x", None, None);
        let others = set("mojang", "x", None, Some("@a"));
        assert!(own.authorize(&cfg, 0).is_ok());
        assert_eq!(others.authorize(&cfg, 0), Err(CommandError::TargetsPermission { needed: 2 }));
        assert!(others.authorize(&cfg, 2).is_ok());
        assert!(SkinCommand::Refresh.authorize(&cfg, 0).is_ok());
        assert_eq!(SkinCommand::ConfigReload.authorize(&cfg, 3), Err(CommandError::Permission { needed: 4 }));
        assert!(SkinCommand::ConfigReload.authorize(&cfg, 4).is_ok());

        let strict = CommandConfig { enabled: true, permission_level: 2, targets_permission_level: 3 };
        assert_eq!(own.authorize(&strict, 1), Err(CommandError::Permission { needed: 2 }));
        assert!(own.authorize(&strict, 2).is_ok());
        assert_eq!(others.authorize(&strict, 2), Err(CommandError::TargetsPermission { needed: 3 }));

        let off = CommandConfig { enabled: false, ..CommandConfig::default() };
        assert_eq!(own.authorize(&off, 4), Err(CommandError::Disabled));
        assert_eq!(SkinCommand::Refresh.authorize(&off, 4), Err(CommandError::Disabled));
        assert!(SkinCommand::ConfigReload.authorize(&off, 4).is_ok(), "config reload ignores command.enabled");
    }

    #[test]
    fn visibility() {
        let cfg = CommandConfig::default();
        assert!(command_visible(&cfg, 0));
        let off = CommandConfig { enabled: false, ..cfg };
        assert!(!command_visible(&off, 3));
        assert!(command_visible(&off, 4), "owners still get /skin config reload");
        let strict = CommandConfig { permission_level: 2, ..cfg };
        assert!(!command_visible(&strict, 1));
    }

    #[test]
    fn syntax_from_registry_lists_public_providers_only() {
        use crate::logic::tests::Mock;
        let mut reg = ProviderRegistry::new();
        reg.register("mojang", Mock::new("mojang", ParameterType::Username), true);
        reg.register("hidden", Mock::new("hidden", ParameterType::Username), false);
        let s = CommandSyntax::from_registry(&reg);
        assert_eq!(s.providers.len(), 1);
        assert!(matches!(parse("set hidden x", &s), Err(ParseError::UnknownProvider(..))));
        assert!(parse("set mojang x", &s).is_ok());
    }
}
