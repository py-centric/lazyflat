#![forbid(unsafe_code)]
//! Flatpak discovery, permission parser, update/search parsers, toggle preview
//! command builder, sandbox risk scorer, and one-click launcher for `lazyflat-gpui`.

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
    pub origin: String,
    pub is_runtime: bool,
    pub update_available: Option<String>,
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
            flags.push(format!(
                "{}={}",
                p.category.override_flag(p.enabled),
                p.token
            ));
        }
        if flags.is_empty() {
            format!("flatpak override --user {}", self.app_id)
        } else {
            format!(
                "flatpak override --user {} {}",
                flags.join(" "),
                self.app_id
            )
        }
    }
}

/// A pending Flatpak update reported by `flatpak remote-ls --updates`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateEntry {
    pub name: String,
    pub app_id: String,
    pub version: String,
    pub branch: String,
    pub origin: String,
}

/// A Flathub search result reported by `flatpak search`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FlathubSearchResult {
    pub name: String,
    pub description: String,
    pub app_id: String,
    pub version: String,
    pub branch: String,
    pub remotes: String,
}

fn weight_and_note(cat: PermissionCategory, token: &str) -> (u8, &'static str) {
    match cat {
        PermissionCategory::Filesystem => match token {
            "host" | "host-os" | "host-etc" => {
                (35, "Broad host filesystem access; high sandbox escape risk")
            }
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

/// Parse `flatpak list --columns=name,description,application,version,branch,origin`.
pub fn parse_flatpak_list(stdout: &str, is_runtime: bool) -> Vec<FlatpakAppRecord> {
    let mut apps = Vec::new();
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 3 {
            let app_id = parts[2].trim().to_string();
            let origin = parts
                .get(5)
                .copied()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("flathub")
                .to_string();
            apps.push(FlatpakAppRecord {
                name: parts[0].trim().to_string(),
                description: parts[1].trim().to_string(),
                app_id,
                version: parts.get(3).copied().unwrap_or("").trim().to_string(),
                branch: parts.get(4).copied().unwrap_or("stable").trim().to_string(),
                origin,
                is_runtime,
                update_available: None,
                permissions: Vec::new(),
                from_host: true,
            });
        }
    }
    apps
}

/// Parse `flatpak remote-ls --updates --columns=name,application,version,branch,origin`.
pub fn parse_flatpak_updates(stdout: &str) -> Vec<UpdateEntry> {
    let mut updates = Vec::new();
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 2 {
            updates.push(UpdateEntry {
                name: parts[0].trim().to_string(),
                app_id: parts[1].trim().to_string(),
                version: parts.get(2).copied().unwrap_or("latest").trim().to_string(),
                branch: parts.get(3).copied().unwrap_or("stable").trim().to_string(),
                origin: parts
                    .get(4)
                    .copied()
                    .unwrap_or("flathub")
                    .trim()
                    .to_string(),
            });
        }
    }
    updates
}

/// Parse `flatpak search --columns=name,description,application,version,branch,remotes`.
pub fn parse_flathub_search(stdout: &str) -> Vec<FlathubSearchResult> {
    let mut results = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("no matches found") {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 3 {
            results.push(FlathubSearchResult {
                name: parts[0].trim().to_string(),
                description: parts[1].trim().to_string(),
                app_id: parts[2].trim().to_string(),
                version: parts.get(3).copied().unwrap_or("").trim().to_string(),
                branch: parts.get(4).copied().unwrap_or("stable").trim().to_string(),
                remotes: parts
                    .get(5)
                    .copied()
                    .unwrap_or("flathub")
                    .trim()
                    .to_string(),
            });
        }
    }
    results
}

/// Discover installed Flatpak apps and runtimes from the local system, loading real
/// permissions for each app. Falls back to representative demo records if unavailable.
pub fn load_installed_flatpaks() -> (Vec<FlatpakAppRecord>, String) {
    let app_output = Command::new("flatpak")
        .args([
            "list",
            "--app",
            "--columns=name,description,application,version,branch,origin",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();

    let runtime_output = Command::new("flatpak")
        .args([
            "list",
            "--runtime",
            "--columns=name,description,application,version,branch,origin",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();

    match app_output {
        Ok(out) if out.status.success() => {
            let mut records = parse_flatpak_list(&String::from_utf8_lossy(&out.stdout), false);
            let app_count = records.len();
            for app in &mut records {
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
            let mut runtime_count = 0usize;
            if let Ok(rt_out) = runtime_output
                && rt_out.status.success()
            {
                let rts = parse_flatpak_list(&String::from_utf8_lossy(&rt_out.stdout), true);
                runtime_count = rts.len();
                records.extend(rts);
            }
            if records.is_empty() {
                return (
                    sample_flatpak_apps(),
                    "No host Flatpaks installed - displaying reference sandbox audit catalog"
                        .to_string(),
                );
            }
            (
                records,
                format!("Loaded {app_count} apps and {runtime_count} runtimes from host"),
            )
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

/// Representative fallback records used in tests or when no host Flatpaks exist.
pub fn sample_flatpak_apps() -> Vec<FlatpakAppRecord> {
    vec![
        FlatpakAppRecord {
            name: "Firefox".to_string(),
            description: "Mozilla Web Browser".to_string(),
            app_id: "org.mozilla.firefox".to_string(),
            version: "136.0".to_string(),
            branch: "stable".to_string(),
            origin: "flathub".to_string(),
            is_runtime: false,
            update_available: Some("136.0.1".to_string()),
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
            origin: "flathub".to_string(),
            is_runtime: false,
            update_available: None,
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
            origin: "flathub".to_string(),
            is_runtime: false,
            update_available: None,
            permissions: parse_permissions_ini(
                "[Context]\nsockets=wayland;\nfilesystems=xdg-data/flatpak/overrides:create;\n",
            ),
            from_host: false,
        },
        FlatpakAppRecord {
            name: "Freedesktop Platform".to_string(),
            description: "Shared Flatpak runtime libraries".to_string(),
            app_id: "org.freedesktop.Platform".to_string(),
            version: "24.08".to_string(),
            branch: "24.08".to_string(),
            origin: "flathub".to_string(),
            is_runtime: true,
            update_available: Some("24.08.15".to_string()),
            permissions: Vec::new(),
            from_host: false,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_permissions_and_scores_risk() {
        let ini = "[Context]\nshared=network;ipc;other;\nsockets=x11;wayland;system-bus;pulseaudio;ssh-auth;\ndevices=all;dri;kvm;\nfilesystems=host;home;xdg-download:ro;!xdg-music;\n";
        let perms = parse_permissions_ini(ini);
        assert_eq!(perms.len(), 15);
        assert!(perms.iter().any(|p| p.token == "xdg-music" && !p.enabled));
        let app = FlatpakAppRecord {
            name: "Test".to_string(),
            description: "Desc".to_string(),
            app_id: "org.example.Test".to_string(),
            version: "1.0".to_string(),
            branch: "stable".to_string(),
            origin: "flathub".to_string(),
            is_runtime: false,
            update_available: None,
            permissions: perms,
            from_host: false,
        };
        assert!(app.risk_score() >= 75);
        assert_eq!(app.risk_level(), RiskLevel::Critical);
        assert_eq!(RiskLevel::Low.label(), "LOW");
        assert_eq!(RiskLevel::Medium.label(), "MEDIUM");
        assert_eq!(RiskLevel::High.label(), "HIGH");
        assert_eq!(RiskLevel::Critical.label(), "CRITICAL");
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

        // Runtime with no permissions still formats a clean command
        assert_eq!(
            apps[3].override_preview_command(),
            "flatpak override --user org.freedesktop.Platform"
        );
    }

    #[test]
    fn parses_tab_separated_list_updates_and_flathub_search() {
        let out = "Firefox\tWeb Browser\torg.mozilla.firefox\t136.0\tstable\tflathub\n\n";
        let apps = parse_flatpak_list(out, false);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].app_id, "org.mozilla.firefox");
        assert_eq!(apps[0].origin, "flathub");
        assert!(!apps[0].is_runtime);

        let upd = parse_flatpak_updates("Firefox\torg.mozilla.firefox\t136.0.1\tstable\tflathub\n");
        assert_eq!(upd.len(), 1);
        assert_eq!(upd[0].version, "136.0.1");

        let search = parse_flathub_search(
            "No matches found\nVLC\tMedia Player\torg.videolan.VLC\t3.0.21\tstable\tflathub\n",
        );
        assert_eq!(search.len(), 1);
        assert_eq!(search[0].app_id, "org.videolan.VLC");
    }
}
