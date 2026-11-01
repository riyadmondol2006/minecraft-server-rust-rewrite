//! Role-based access control.
//!
//! Global roles: owner > admin > operator > viewer. Owners and admins can access every instance.
//! Operators and viewers only see instances they are granted (table `instance_access`); the
//! effective role on an instance is `min(global role, granted role)`.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Viewer = 0,
    Operator = 1,
    Admin = 2,
    Owner = 3,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        Some(match s {
            "viewer" => Role::Viewer,
            "operator" => Role::Operator,
            "admin" => Role::Admin,
            "owner" => Role::Owner,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Viewer => "viewer",
            Role::Operator => "operator",
            Role::Admin => "admin",
            Role::Owner => "owner",
        }
    }
}

/// Instance-scoped permissions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Perm {
    /// Status, metrics, console output, logs, player list.
    View,
    /// Send console commands, kick, system messages.
    Console,
    /// Start / stop / restart / kill.
    Control,
    /// Allowlist, bans, operators.
    Players,
    /// On-demand backups and pre-generation.
    Backup,
    Pregen,
    /// Restore backups, edit settings/gamerules/datapacks, worlds, files, schedules.
    Manage,
    /// Create / delete instances, change engine/JVM/resource configuration.
    Admin,
}

pub fn role_allows(role: Role, perm: Perm) -> bool {
    let needed = match perm {
        Perm::View => Role::Viewer,
        Perm::Console | Perm::Control | Perm::Players | Perm::Backup | Perm::Pregen => Role::Operator,
        Perm::Manage | Perm::Admin => Role::Admin,
    };
    role >= needed
}

/// Effective role of a user on an instance (None = no access).
pub fn effective_role(global: Role, granted: Option<Role>) -> Option<Role> {
    if global >= Role::Admin {
        return Some(global);
    }
    granted.map(|g| g.min(global))
}

/// Panel-wide permissions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelPerm {
    /// Create instances.
    CreateInstance,
    /// Manage users (admins cannot touch owners or grant owner).
    ManageUsers,
    /// View the full audit log.
    ViewAudit,
    /// Webhooks and panel settings.
    PanelSettings,
}

pub fn panel_allows(role: Role, perm: PanelPerm) -> bool {
    match perm {
        PanelPerm::CreateInstance | PanelPerm::ManageUsers | PanelPerm::ViewAudit | PanelPerm::PanelSettings => {
            role >= Role::Admin
        }
    }
}

/// Can `actor` create/modify/delete a user that has (or will have) role `target`?
pub fn can_manage_user(actor: Role, target: Role) -> bool {
    match actor {
        Role::Owner => true,
        Role::Admin => target < Role::Admin,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix() {
        assert!(role_allows(Role::Viewer, Perm::View));
        assert!(!role_allows(Role::Viewer, Perm::Console));
        assert!(role_allows(Role::Operator, Perm::Control));
        assert!(!role_allows(Role::Operator, Perm::Manage));
        assert!(role_allows(Role::Admin, Perm::Admin));
        assert_eq!(effective_role(Role::Operator, None), None);
        assert_eq!(effective_role(Role::Operator, Some(Role::Admin)), Some(Role::Operator));
        assert_eq!(effective_role(Role::Viewer, Some(Role::Operator)), Some(Role::Viewer));
        assert_eq!(effective_role(Role::Admin, None), Some(Role::Admin));
        assert!(can_manage_user(Role::Owner, Role::Owner));
        assert!(!can_manage_user(Role::Admin, Role::Admin));
        assert!(can_manage_user(Role::Admin, Role::Operator));
        assert!(!can_manage_user(Role::Operator, Role::Viewer));
        assert!(!panel_allows(Role::Operator, PanelPerm::CreateInstance));
    }
}
