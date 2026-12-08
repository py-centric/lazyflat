#![forbid(unsafe_code)]
//! Pure filter, search, keyboard navigation, and state reconciliation logic
//! for `lazyflat-gpui`.

use crate::commands::{CompletedAction, FlatpakAction};
use crate::flatpak::{
    FlathubSearchResult, FlatpakAppRecord, UpdateEntry, parse_flathub_search,
    parse_flatpak_updates, parse_permissions_ini,
};

/// Filter chips displayed in the Lazyflat search & filter bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterChip {
    All,
    Apps,
    Runtimes,
    UpdatesAvailable,
    HighRisk,
}

impl FilterChip {
    pub const ALL: [FilterChip; 5] = [
        FilterChip::All,
        FilterChip::Apps,
        FilterChip::Runtimes,
        FilterChip::UpdatesAvailable,
        FilterChip::HighRisk,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Apps => "Apps",
            Self::Runtimes => "Runtimes",
            Self::UpdatesAvailable => "Updates Available",
            Self::HighRisk => "High Risk (>=50)",
        }
    }
}

/// Which text input currently receives keyboard characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveInput {
    Search,
    FlathubSearch,
    None,
}

/// Pure application state for `lazyflat-gpui` (fully unit-testable without a display).
#[derive(Debug, Clone)]
pub struct LazyflatState {
    pub apps: Vec<FlatpakAppRecord>,
    pub selected_idx: usize,
    pub filter: FilterChip,
    pub search_query: String,
    pub flathub_query: String,
    pub flathub_results: Vec<FlathubSearchResult>,
    pub active_input: ActiveInput,
    pub status_line: String,
}

impl LazyflatState {
    pub fn new(apps: Vec<FlatpakAppRecord>, status_line: String) -> Self {
        Self {
            apps,
            selected_idx: 0,
            filter: FilterChip::All,
            search_query: String::new(),
            flathub_query: String::new(),
            flathub_results: Vec::new(),
            active_input: ActiveInput::Search,
            status_line,
        }
    }

    /// Compute indices into `self.apps` matching the active filter chip and live search query.
    pub fn filtered_indices(&self) -> Vec<usize> {
        let needle = self.search_query.trim().to_ascii_lowercase();
        self.apps
            .iter()
            .enumerate()
            .filter(|(_, app)| self.matches_filter(app) && Self::matches_query(app, &needle))
            .map(|(idx, _)| idx)
            .collect()
    }

    fn matches_filter(&self, app: &FlatpakAppRecord) -> bool {
        match self.filter {
            FilterChip::All => true,
            FilterChip::Apps => !app.is_runtime,
            FilterChip::Runtimes => app.is_runtime,
            FilterChip::UpdatesAvailable => app.update_available.is_some(),
            FilterChip::HighRisk => app.risk_score() >= 50,
        }
    }

    fn matches_query(app: &FlatpakAppRecord, needle: &str) -> bool {
        if needle.is_empty() {
            return true;
        }
        app.name.to_ascii_lowercase().contains(needle)
            || app.app_id.to_ascii_lowercase().contains(needle)
            || app.branch.to_ascii_lowercase().contains(needle)
            || app.origin.to_ascii_lowercase().contains(needle)
    }

    /// Position of `selected_idx` within `filtered_indices()`, if present.
    pub fn selected_filtered_pos(&self) -> Option<usize> {
        let visible = self.filtered_indices();
        visible.iter().position(|&idx| idx == self.selected_idx)
    }

    /// Ensure `selected_idx` points to a visible item after search/filter changes.
    pub fn ensure_valid_selection(&mut self) {
        let visible = self.filtered_indices();
        if visible.is_empty() {
            return;
        }
        if !visible.contains(&self.selected_idx) {
            self.selected_idx = visible[0];
        }
    }

    /// Move selection up or down by `delta` rows inside the filtered list.
    /// Returns the new filtered position so the UI can scroll it into view.
    pub fn move_selection(&mut self, delta: isize) -> Option<usize> {
        let visible = self.filtered_indices();
        if visible.is_empty() {
            return None;
        }
        let current_pos = visible
            .iter()
            .position(|&idx| idx == self.selected_idx)
            .unwrap_or(0) as isize;
        let max_pos = (visible.len() - 1) as isize;
        let next_pos = (current_pos + delta).clamp(0, max_pos) as usize;
        self.selected_idx = visible[next_pos];
        Some(next_pos)
    }

    pub fn set_filter(&mut self, chip: FilterChip) {
        self.filter = chip;
        self.ensure_valid_selection();
    }

    pub fn push_input_str(&mut self, s: &str) {
        match self.active_input {
            ActiveInput::Search => {
                self.search_query.push_str(s);
                self.ensure_valid_selection();
            }
            ActiveInput::FlathubSearch => {
                self.flathub_query.push_str(s);
            }
            ActiveInput::None => {}
        }
    }

    pub fn backspace_input(&mut self) {
        match self.active_input {
            ActiveInput::Search => {
                self.search_query.pop();
                self.ensure_valid_selection();
            }
            ActiveInput::FlathubSearch => {
                self.flathub_query.pop();
            }
            ActiveInput::None => {}
        }
    }

    pub fn clear_active_input(&mut self) {
        match self.active_input {
            ActiveInput::Search => {
                self.search_query.clear();
                self.ensure_valid_selection();
            }
            ActiveInput::FlathubSearch => {
                self.flathub_query.clear();
            }
            ActiveInput::None => {}
        }
    }

    pub fn selected_app(&self) -> Option<&FlatpakAppRecord> {
        self.apps.get(self.selected_idx)
    }

    pub fn toggle_permission(&mut self, app_idx: usize, perm_idx: usize) -> Option<String> {
        let app = self.apps.get_mut(app_idx)?;
        let perm = app.permissions.get_mut(perm_idx)?;
        perm.enabled = !perm.enabled;
        let cat = perm.category.label();
        let tok = perm.token.clone();
        let score = app.risk_score();
        let msg = format!("Preview toggled {cat}={tok} -> Sandbox Risk Score: {score}/100");
        self.status_line = msg.clone();
        Some(msg)
    }

    /// Apply parsed `flatpak remote-ls --updates` entries onto installed records.
    pub fn apply_updates(&mut self, updates: &[UpdateEntry]) -> usize {
        for app in &mut self.apps {
            app.update_available = None;
        }
        let mut matched = 0usize;
        for upd in updates {
            for app in &mut self.apps {
                if app.app_id == upd.app_id {
                    let ver = if upd.version.is_empty() {
                        "update".to_string()
                    } else {
                        upd.version.clone()
                    };
                    app.update_available = Some(ver);
                    matched += 1;
                }
            }
        }
        matched
    }

    /// Update parsed permissions for a specific app ID from `flatpak info --show-permissions`.
    pub fn apply_permissions_ini(&mut self, app_id: &str, raw_ini: &str) -> bool {
        let parsed = parse_permissions_ini(raw_ini);
        if let Some(app) = self.apps.iter_mut().find(|a| a.app_id == app_id) {
            app.permissions = parsed;
            true
        } else {
            false
        }
    }

    /// Reconcile a completed background `FlatpakAction` into `LazyflatState`.
    /// Returns `true` if installed records should be reloaded from host.
    pub fn apply_completed_action(&mut self, done: &CompletedAction) -> bool {
        match &done.action {
            FlatpakAction::CheckUpdates => {
                if done.exit_code == 0 {
                    let updates = parse_flatpak_updates(&done.stdout);
                    let count = self.apply_updates(&updates);
                    self.status_line = format!(
                        "Update check complete: {} update(s) available ({count} matched installed)",
                        updates.len()
                    );
                } else {
                    self.status_line =
                        format!("Check updates failed (exit code {})", done.exit_code);
                }
                false
            }
            FlatpakAction::InspectPermissions(app_id) => {
                if done.exit_code == 0 {
                    self.apply_permissions_ini(app_id, &done.stdout);
                    self.status_line = format!("Refreshed permissions for {app_id}");
                } else {
                    self.status_line = format!(
                        "Inspect permissions failed for {app_id} (exit {})",
                        done.exit_code
                    );
                }
                false
            }
            FlatpakAction::FlathubSearch(query) => {
                if done.exit_code == 0 {
                    self.flathub_results = parse_flathub_search(&done.stdout);
                    self.status_line = format!(
                        "Flathub search '{query}': {} match(es)",
                        self.flathub_results.len()
                    );
                } else {
                    self.status_line =
                        format!("Flathub search '{query}' failed (exit {})", done.exit_code);
                }
                false
            }
            FlatpakAction::UpdateAll
            | FlatpakAction::UpdateSelected(_)
            | FlatpakAction::Uninstall(_)
            | FlatpakAction::FlathubInstall(_) => {
                if done.exit_code == 0 {
                    self.status_line = "Flatpak operation completed successfully".to_string();
                    true
                } else {
                    self.status_line =
                        format!("Flatpak operation failed (exit code {})", done.exit_code);
                    false
                }
            }
            FlatpakAction::LaunchApp(app_id) => {
                self.status_line = format!("Launched {app_id}");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flatpak::sample_flatpak_apps;

    #[test]
    fn filters_by_chip_and_search_fields() {
        let mut state = LazyflatState::new(sample_flatpak_apps(), "Ready".to_string());
        assert_eq!(FilterChip::ALL.len(), 5);
        assert_eq!(FilterChip::All.label(), "All");
        assert_eq!(FilterChip::Apps.label(), "Apps");
        assert_eq!(FilterChip::Runtimes.label(), "Runtimes");
        assert_eq!(FilterChip::UpdatesAvailable.label(), "Updates Available");
        assert_eq!(FilterChip::HighRisk.label(), "High Risk (>=50)");

        assert_eq!(state.filtered_indices().len(), 4);

        state.set_filter(FilterChip::Apps);
        assert_eq!(state.filtered_indices().len(), 3);

        state.set_filter(FilterChip::Runtimes);
        assert_eq!(state.filtered_indices(), vec![3]);
        assert_eq!(state.selected_idx, 3);

        state.set_filter(FilterChip::UpdatesAvailable);
        assert_eq!(state.filtered_indices(), vec![0, 3]);

        state.set_filter(FilterChip::HighRisk);
        assert_eq!(state.filtered_indices(), vec![0, 1]);

        state.set_filter(FilterChip::All);
        // Search by app_id
        state.search_query = "mozilla".to_string();
        assert_eq!(state.filtered_indices(), vec![0]);
        // Search by branch
        state.search_query = "24.08".to_string();
        assert_eq!(state.filtered_indices(), vec![3]);
        // Search by origin
        state.search_query = "flathub".to_string();
        assert_eq!(state.filtered_indices().len(), 4);
    }

    #[test]
    fn keyboard_navigation_and_input_editing_work() {
        let mut state = LazyflatState::new(sample_flatpak_apps(), "Ready".to_string());
        assert_eq!(state.selected_filtered_pos(), Some(0));
        assert_eq!(state.move_selection(1), Some(1));
        assert_eq!(state.selected_idx, 1);
        assert_eq!(state.move_selection(10), Some(3));
        assert_eq!(state.selected_idx, 3);
        assert_eq!(state.move_selection(-10), Some(0));
        assert_eq!(state.selected_idx, 0);

        state.active_input = ActiveInput::Search;
        state.push_input_str("flatseal");
        assert_eq!(state.filtered_indices(), vec![2]);
        assert_eq!(state.selected_idx, 2);
        state.backspace_input();
        assert_eq!(state.search_query, "flatsea");
        state.clear_active_input();
        assert!(state.search_query.is_empty());

        state.active_input = ActiveInput::FlathubSearch;
        state.push_input_str("vlc");
        assert_eq!(state.flathub_query, "vlc");
        state.backspace_input();
        assert_eq!(state.flathub_query, "vl");
        state.clear_active_input();
        assert!(state.flathub_query.is_empty());

        assert!(state.selected_app().is_some());
        assert!(state.toggle_permission(1, 0).is_some());
    }

    #[test]
    fn reconciles_completed_actions() {
        let mut state = LazyflatState::new(sample_flatpak_apps(), "Ready".to_string());

        let check_done = CompletedAction {
            action: FlatpakAction::CheckUpdates,
            exit_code: 0,
            stdout: "Flatseal\tcom.github.tchx84.Flatseal\t2.4.0\tstable\tflathub\n".to_string(),
        };
        assert!(!state.apply_completed_action(&check_done));
        assert_eq!(state.apps[2].update_available.as_deref(), Some("2.4.0"));
        assert!(state.apps[0].update_available.is_none());

        let inspect_done = CompletedAction {
            action: FlatpakAction::InspectPermissions("org.mozilla.firefox".to_string()),
            exit_code: 0,
            stdout: "[Context]\nshared=network;\n".to_string(),
        };
        assert!(!state.apply_completed_action(&inspect_done));
        assert_eq!(state.apps[0].permissions.len(), 1);

        let search_done = CompletedAction {
            action: FlatpakAction::FlathubSearch("vlc".to_string()),
            exit_code: 0,
            stdout: "VLC\tMedia Player\torg.videolan.VLC\t3.0.21\tstable\tflathub\n".to_string(),
        };
        assert!(!state.apply_completed_action(&search_done));
        assert_eq!(state.flathub_results.len(), 1);

        let update_all_ok = CompletedAction {
            action: FlatpakAction::UpdateAll,
            exit_code: 0,
            stdout: String::new(),
        };
        assert!(state.apply_completed_action(&update_all_ok));

        let update_all_fail = CompletedAction {
            action: FlatpakAction::UpdateAll,
            exit_code: 1,
            stdout: String::new(),
        };
        assert!(!state.apply_completed_action(&update_all_fail));
    }
}
