#![forbid(unsafe_code)]
//! Flatpak discovery, permission parser, toggle preview command builder,
//! sandbox risk scorer, and one-click launcher for `lazyflat-gpui`.

use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum PermissionCategory {
    Filesystem,
    Network,
    Device,
    Socket,
}

impl PermissionCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::Filesystem => "Filesystem",
            Self::Network => "Network",
            Self::Device => "Devices",
            Self::Socket => "Sockets",
        }
    }

    pub fn override_flag(self, enabled: bool) -> &'static str {
        match (self, enabled) {
            (Self::Filesystem, true) => "--filesystem",
            (Self::Filesystem, false) => "--nofilesystem",
            (Self::Network, true) => "--share",
            (Self::Network, false) => "--unshare",
            (Self::Device, true) => "--device",
            (Self::Device, false) => "--nodevice",
            (Self::Socket, true) => "--socket",
            (Self::Socket, false) => "--nosocket",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PermissionEntry {
    pub category: PermissionCategory,
    pub token: String,
    pub enabled: bool,
    pub risk_weight: u8,
    pub explanation: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum RiskLevel {
    Low,
    Medium,
    High,
    Critical,
}

impl RiskLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "LOW",
            Self::Medium => "MEDIUM",
            Self::High => "HIGH",
            Self::Critical => "CRITICAL",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FlatpakAppRecord {
    pub name: String,
    pub description: String,
    pub app_id: String,
    pub version: String,
    pub branch: String,
    pub permissions: Vec<PermissionEntry>,
    pub from_host: bool,
}

impl FlatpakAppRecord {
    /// Compute deterministic 0-100 sandbox risk score from currently enabled permissions.
    pub fn risk_score(&self) -> u8 {
        let sum: u16 = self
            .permissions
            .iter()
            .filter(|p| p.enabled)
            .map(|p| u16::from(p.risk_weight))
            .sum();
        sum.min(100) as u8
    }

    pub fn risk_level(&self) -> RiskLevel {
        match self.risk_score() {
            0..=24 => RiskLevel::Low,
            25..=49 => RiskLevel::Medium,
            50..=74 => RiskLevel::High,
            _ => RiskLevel::Critical,
        }
    }

    /// Build the exact `flatpak override --user` command preview for all toggled permissions.
    pub fn override_preview_command(&self) -> String {
        let mut flags = Vec::new();
        for p in &self.permissions {
            flags.push(format!("{}={}", p.category.override_flag(p.enabled), p.token));
        }
        if flags.is_empty() {
            format!("flatpak override --user {}", self.app_id)
        } else {
            format!("flatpak override --user {} {}", flags.join(" "), self.app_id)
        }
    }
}

fn weight_and_note(cat: PermissionCategory, token: &str) -> (u8, &'static str) {
    match cat {
        PermissionCategory::Filesystem => match token {
            "host" | "host-os" | "host-etc" => (35, "Broad host filesystem access; high sandbox escape risk"),
            "home" => (20, "Full user HOME directory read/write exposure"),
            t if t.ends_with(":ro") => (5, "Read-only scoped directory mount"),
            _ => (10, "Scoped user directory mount"),
        },
        PermissionCategory::Network => match token {
            "network" => (10, "Outbound and inbound network socket access"),
            "ipc" => (8, "Shared IPC namespace with host"),
            _ => (5, "Shared namespace capability"),
        },
        PermissionCategory::Device => match token {
            "all" => (20, "Unrestricted access to all /dev hardware devices"),
            "dri" => (5, "GPU hardware acceleration (/dev/dri)"),
            _ => (10, "Specific host device passthrough"),
        },
        PermissionCategory::Socket => match token {
            "x11" | "fallback-x11" => (15, "X11 display socket allows keylogging/screen capture"),
            "system-bus" => (20, "Direct host D-Bus system bus access"),
            "session-bus" => (15, "Unfiltered D-Bus session bus access"),
            "wayland" => (3, "Isolated Wayland compositor protocol"),
            "pulseaudio" => (4, "Audio playback/capture socket"),
            _ => (8, "Host Unix socket exposure"),
        },
    }
}

/// Parse `flatpak info --show-permissions` INI output into categorized permissions.
pub fn parse_permissions_ini(raw: &str) -> Vec<PermissionEntry> {
    let mut entries = Vec::new();
    let mut in_context = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_context = trimmed == "[Context]";
            continue;
        }
        if !in_context || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        let cat = match key.trim() {
            "filesystems" => PermissionCategory::Filesystem,
            "shared" => PermissionCategory::Network,
            "devices" => PermissionCategory::Device,
            "sockets" => PermissionCategory::Socket,
            _ => continue,
        };
        for tok in val.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let (enabled, clean) = if let Some(rest) = tok.strip_prefix('!') {
                (false, rest)
            } else {
                (true, tok)
            };
            let (risk_weight, explanation) = weight_and_note(cat, clean);
            entries.push(PermissionEntry {
                category: cat,
                token: clean.to_string(),
                enabled,
                risk_weight,
                explanation: explanation.to_string(),
            });
        }
    }
    entries
}

/// Parse `flatpak list --app --columns=name,description,application,version,branch`.
pub fn parse_flatpak_list(stdout: &str) -> Vec<FlatpakAppRecord> {
    let mut apps = Vec::new();
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 3 {
            let app_id = parts[2].trim().to_string();
            apps.push(FlatpakAppRecord {
                name: parts[0].trim().to_string(),
                description: parts[1].trim().to_string(),
                app_id,
                version: parts.get(3).copied().unwrap_or("").trim().to_string(),
                branch: parts.get(4).copied().unwrap_or("stable").trim().to_string(),
                permissions: Vec::new(),
                from_host: true,
            });
        }
    }
    apps
}

/// Discover installed Flatpak apps from the local system, loading real permissions
/// for each app. Falls back to representative demo apps if no Flatpaks are installed.
pub fn load_installed_flatpaks() -> (Vec<FlatpakAppRecord>, String) {
    let output = Command::new("flatpak")
        .args([
            "list",
            "--app",
            "--columns=name,description,application,version,branch",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let mut apps = parse_flatpak_list(&String::from_utf8_lossy(&out.stdout));
            if apps.is_empty() {
                return (
                    sample_flatpak_apps(),
                    "No host Flatpaks installed - displaying reference sandbox audit catalog".to_string(),
                );
            }
            for app in &mut apps {
                if let Ok(perm_out) = Command::new("flatpak")
                    .args(["info", "--show-permissions", &app.app_id])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .output()
                    && perm_out.status.success()
                {
                    app.permissions =
                        parse_permissions_ini(&String::from_utf8_lossy(&perm_out.stdout));
                }
            }
            let count = apps.len();
            (apps, format!("Loaded {count} installed Flatpak apps from host"))
        }
        _ => (
            sample_flatpak_apps(),
            "flatpak CLI unavailable - displaying reference sandbox audit catalog".to_string(),
        ),
    }
}

/// Launch a Flatpak app in the background via `flatpak run <app_id>`.
pub fn launch_flatpak_app(app_id: &str) -> Result<u32, String> {
    Command::new("flatpak")
        .args(["run", app_id])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|child| child.id())
        .map_err(|e| format!("failed to launch {app_id}: {e}"))
}

/// Representative fallback apps used in tests or when no host Flatpaks exist.
pub fn sample_flatpak_apps() -> Vec<FlatpakAppRecord> {
    vec![
        FlatpakAppRecord {
            name: "Firefox".to_string(),
            description: "Mozilla Web Browser".to_string(),
            app_id: "org.mozilla.firefox".to_string(),
            version: "136.0".to_string(),
            branch: "stable".to_string(),
            permissions: parse_permissions_ini(
                "[Context]\nshared=network;ipc;\nsockets=wayland;fallback-x11;pulseaudio;\ndevices=dri;\nfilesystems=xdg-download;\n",
            ),
            from_host: false,
        },
        FlatpakAppRecord {
            name: "VS Code (Flatpak)".to_string(),
            description: "Code Editor with broad host access".to_string(),
            app_id: "com.visualstudio.code".to_string(),
            version: "1.98.0".to_string(),
            branch: "stable".to_string(),
            permissions: parse_permissions_ini(
                "[Context]\nshared=network;ipc;\nsockets=x11;session-bus;ssh-auth;\ndevices=all;\nfilesystems=host;home;\n",
            ),
            from_host: false,
        },
        FlatpakAppRecord {
            name: "Flatseal".to_string(),
            description: "Review and modify Flatpak permissions".to_string(),
            app_id: "com.github.tchx84.Flatseal".to_string(),
            version: "2.3.0".to_string(),
            branch: "stable".to_string(),
            permissions: parse_permissions_ini(
                "[Context]\nsockets=wayland;\nfilesystems=xdg-data/flatpak/overrides:create;\n",
            ),
            from_host: false,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_permissions_and_scores_risk() {
        let ini = "[Context]\nshared=network;ipc;\nsockets=x11;wayland;\ndevices=all;\nfilesystems=host;xdg-download:ro;\n";
        let perms = parse_permissions_ini(ini);
        assert_eq!(perms.len(), 7);
        let app = FlatpakAppRecord {
            name: "Test".to_string(),
            description: "Desc".to_string(),
            app_id: "org.example.Test".to_string(),
            version: "1.0".to_string(),
            branch: "stable".to_string(),
            permissions: perms,
            from_host: false,
        };
        assert!(app.risk_score() >= 75);
        assert_eq!(app.risk_level(), RiskLevel::Critical);
    }

    #[test]
    fn toggle_updates_override_preview_and_reduces_score() {
        let mut apps = sample_flatpak_apps();
        let code = &mut apps[1];
        let before = code.risk_score();
        for p in &mut code.permissions {
            if p.token == "host" || p.token == "all" {
                p.enabled = false;
            }
        }
        assert!(code.risk_score() < before);
        let cmd = code.override_preview_command();
        assert!(cmd.contains("--nofilesystem=host"));
        assert!(cmd.contains("--nodevice=all"));
    }

    #[test]
    fn parses_tab_separated_flatpak_list() {
        let out = "Firefox\tWeb Browser\torg.mozilla.firefox\t136.0\tstable\n";
        let apps = parse_flatpak_list(out);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].app_id, "org.mozilla.firefox");
    }
}
