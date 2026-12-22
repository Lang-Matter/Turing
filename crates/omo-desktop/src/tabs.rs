//! Workspace-scoped top-level Thread tabs and linked-projects persistence.
//!
//! A **Thread** is a top-level tab representing a collection of linked projects
//! (repositories / workspaces) that hosts one or more vertically stacked Depth-0
//! **Sessions** (always Orchestrators).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DRAG_MIN_DESKTOP: f32 = 96.0;
pub const DRAG_MIN_NARROW: f32 = 48.0;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadMeta {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub linked_projects: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default = "default_open")]
    pub open: bool,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

fn default_open() -> bool {
    true
}

impl ThreadMeta {
    pub fn new(id: impl Into<String>, title: impl Into<String>, now: u64) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            linked_projects: Vec::new(),
            pinned: false,
            open: true,
            created_at: now,
            updated_at: now,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceThreads {
    pub threads: Vec<ThreadMeta>,
    pub active_thread_id: String,
}

impl WorkspaceThreads {
    pub fn new_with_blank(thread_id: impl Into<String>, project: Option<String>, now: u64) -> Self {
        let id = thread_id.into();
        let mut t = ThreadMeta::new(id.clone(), "New thread", now);
        if let Some(p) = project.filter(|s| !s.trim().is_empty()) {
            t.linked_projects.push(p);
        }
        Self {
            threads: vec![t],
            active_thread_id: id,
        }
    }

    pub fn open_threads(&self) -> Vec<&ThreadMeta> {
        let mut pinned: Vec<&ThreadMeta> = self.threads.iter().filter(|t| t.open && t.pinned).collect();
        let unpinned: Vec<&ThreadMeta> = self.threads.iter().filter(|t| t.open && !t.pinned).collect();
        pinned.extend(unpinned);
        pinned
    }

    pub fn get(&self, id: &str) -> Option<&ThreadMeta> {
        self.threads.iter().find(|t| t.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut ThreadMeta> {
        self.threads.iter_mut().find(|t| t.id == id)
    }

    /// Fill missing title/project metadata on an existing Thread without flipping its
    /// `open` flag or `active_thread_id`. Used on startup so resuming a session never
    /// clobbers the saved top-tab order/open/pinned/active state.
    pub fn backfill_thread_meta(
        &mut self,
        id: &str,
        title: Option<&str>,
        project: Option<&str>,
        now: u64,
    ) -> bool {
        let Some(t) = self.get_mut(id) else {
            return false;
        };
        if let Some(ti) = title.filter(|s| !s.trim().is_empty()) {
            if t.title == "New thread" {
                t.title = ti.to_string();
            }
        }
        if let Some(p) = project.filter(|s| !s.trim().is_empty()) {
            if !t.linked_projects.iter().any(|x| x == p) {
                t.linked_projects.push(p.to_string());
            }
        }
        t.updated_at = now;
        true
    }

    /// Append a Thread metadata entry for a persisted session whose Thread is missing from
    /// the saved tab file, without changing the saved `active_thread_id`.
    pub fn attach_thread_without_activating(
        &mut self,
        id: &str,
        title: Option<&str>,
        project: Option<&str>,
        now: u64,
    ) -> &mut ThreadMeta {
        let mut t = ThreadMeta::new(
            id,
            title.filter(|s| !s.trim().is_empty()).unwrap_or("New thread"),
            now,
        );
        if let Some(p) = project.filter(|s| !s.trim().is_empty()) {
            t.linked_projects.push(p.to_string());
        }
        self.threads.push(t);
        self.threads.last_mut().expect("just pushed")
    }

    pub fn active(&self) -> Option<&ThreadMeta> {
        self.get(&self.active_thread_id)
    }

    pub fn ensure_active_thread(&mut self, fallback_id: &str, now: u64) -> String {
        if self
            .threads
            .iter()
            .any(|t| t.id == self.active_thread_id && t.open)
        {
            return self.active_thread_id.clone();
        }
        if let Some(first) = self.threads.iter().find(|t| t.open) {
            self.active_thread_id = first.id.clone();
            return self.active_thread_id.clone();
        }
        self.threads.push(ThreadMeta::new(fallback_id, "New thread", now));
        self.active_thread_id = fallback_id.to_string();
        self.active_thread_id.clone()
    }

    pub fn open_thread(&mut self, id: &str, title: Option<&str>, project: Option<&str>, now: u64) -> &mut ThreadMeta {
        if let Some(pos) = self.threads.iter().position(|t| t.id == id) {
            let t = &mut self.threads[pos];
            t.open = true;
            if let Some(ti) = title.filter(|s| !s.trim().is_empty()) {
                if t.title == "New thread" {
                    t.title = ti.to_string();
                }
            }
            if let Some(p) = project.filter(|s| !s.trim().is_empty()) {
                if !t.linked_projects.iter().any(|x| x == p) {
                    t.linked_projects.push(p.to_string());
                }
            }
            t.updated_at = now;
            self.active_thread_id = id.to_string();
            return &mut self.threads[pos];
        }
        let mut t = ThreadMeta::new(id, title.filter(|s| !s.trim().is_empty()).unwrap_or("New thread"), now);
        if let Some(p) = project.filter(|s| !s.trim().is_empty()) {
            t.linked_projects.push(p.to_string());
        }
        self.threads.push(t);
        self.active_thread_id = id.to_string();
        self.threads.last_mut().expect("just pushed")
    }

    /// Close a Thread tab (hides it from the top strip without deleting history on disk).
    ///
    /// Rules:
    /// - Closing a pinned thread is rejected (returns `CloseOutcome::BlockedPinned`).
    /// - Closing the sole blank open thread is a no-op (`CloseOutcome::SoleBlankNoop`).
    /// - Closing the last non-blank open thread opens a fresh blank thread (`CloseOutcome::ClosedSpawnedBlank`).
    /// - Closing a thread with running sessions keeps those sessions running in background (`CloseOutcome::Closed`).
    pub fn close_thread(
        &mut self,
        id: &str,
        is_blank_only: bool,
        new_blank_id: &str,
        now: u64,
    ) -> CloseOutcome {
        let Some(pos) = self.threads.iter().position(|t| t.id == id && t.open) else {
            return CloseOutcome::NotFound;
        };
        if self.threads[pos].pinned {
            return CloseOutcome::BlockedPinned;
        }
        let open_count = self.threads.iter().filter(|t| t.open).count();
        if open_count == 1 {
            if is_blank_only {
                return CloseOutcome::SoleBlankNoop;
            }
            self.threads[pos].open = false;
            self.threads[pos].updated_at = now;
            let mut blank = ThreadMeta::new(new_blank_id, "New thread", now);
            blank.linked_projects = self.threads[pos].linked_projects.clone();
            self.threads.push(blank);
            self.active_thread_id = new_blank_id.to_string();
            return CloseOutcome::ClosedSpawnedBlank {
                new_thread_id: new_blank_id.to_string(),
            };
        }
        self.threads[pos].open = false;
        self.threads[pos].updated_at = now;
        if self.active_thread_id == id {
            if let Some(next) = self.open_threads().into_iter().next() {
                self.active_thread_id = next.id.clone();
            }
        }
        CloseOutcome::Closed
    }

    pub fn toggle_pin(&mut self, id: &str, now: u64) -> Option<bool> {
        let t = self.get_mut(id)?;
        t.pinned = !t.pinned;
        t.updated_at = now;
        Some(t.pinned)
    }

    pub fn add_linked_project(&mut self, id: &str, project: &str, now: u64) -> bool {
        let clean = project.trim();
        if clean.is_empty() {
            return false;
        }
        let Some(t) = self.get_mut(id) else {
            return false;
        };
        if t.linked_projects.iter().any(|p| p.eq_ignore_ascii_case(clean)) {
            return false;
        }
        t.linked_projects.push(clean.to_string());
        t.updated_at = now;
        true
    }

    pub fn remove_linked_project(&mut self, id: &str, project: &str, now: u64) -> bool {
        let Some(t) = self.get_mut(id) else {
            return false;
        };
        let before = t.linked_projects.len();
        t.linked_projects.retain(|p| p != project);
        if t.linked_projects.len() != before {
            t.updated_at = now;
            true
        } else {
            false
        }
    }

    pub fn cycle_thread(&mut self, delta: isize) -> Option<String> {
        let ordered: Vec<String> = self.open_threads().into_iter().map(|t| t.id.clone()).collect();
        if ordered.is_empty() {
            return None;
        }
        let cur = ordered
            .iter()
            .position(|id| id == &self.active_thread_id)
            .unwrap_or(0) as isize;
        let n = ordered.len() as isize;
        let next = (cur + delta).rem_euclid(n) as usize;
        self.active_thread_id = ordered[next].clone();
        Some(self.active_thread_id.clone())
    }

    /// 1-based tab jump (`Ctrl+1..9`). `Ctrl+9` jumps to the last open tab when more than 9 exist.
    pub fn jump_to_index(&mut self, one_based: usize) -> Option<String> {
        if one_based == 0 {
            return None;
        }
        let ordered: Vec<String> = self.open_threads().into_iter().map(|t| t.id.clone()).collect();
        if ordered.is_empty() {
            return None;
        }
        let target = if one_based >= 9 && ordered.len() > 9 {
            ordered.len() - 1
        } else if one_based - 1 < ordered.len() {
            one_based - 1
        } else {
            return None;
        };
        self.active_thread_id = ordered[target].clone();
        Some(self.active_thread_id.clone())
    }

    pub fn rename_if_default(&mut self, id: &str, prompt: &str, now: u64) {
        if let Some(t) = self.get_mut(id) {
            if t.title == "New thread" {
                let derived = tab_title_from_prompt(prompt);
                if !derived.is_empty() {
                    t.title = derived;
                    t.updated_at = now;
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloseOutcome {
    Closed,
    ClosedSpawnedBlank { new_thread_id: String },
    SoleBlankNoop,
    BlockedPinned,
    NotFound,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TabStripLayout {
    pub visible_indices: Vec<usize>,
    pub overflow_indices: Vec<usize>,
    pub drag_reserve: f32,
}

pub fn drag_reserve(viewport_w: f32) -> f32 {
    if viewport_w < 640.0 {
        DRAG_MIN_NARROW
    } else {
        DRAG_MIN_DESKTOP
    }
}

/// Lay out top thread tabs inside `budget_w`, always keeping `active_idx` visible
/// when possible and collecting remaining tabs into the `▾ +N` overflow menu.
pub fn tab_strip_layout(
    tab_widths: &[f32],
    active_idx: Option<usize>,
    budget_w: f32,
    plus_w: f32,
    overflow_w: f32,
    viewport_w: f32,
) -> TabStripLayout {
    let dr = drag_reserve(viewport_w);
    let total_all: f32 = tab_widths.iter().sum::<f32>() + plus_w;
    if total_all <= budget_w {
        return TabStripLayout {
            visible_indices: (0..tab_widths.len()).collect(),
            overflow_indices: Vec::new(),
            drag_reserve: dr,
        };
    }

    let usable = (budget_w - plus_w - overflow_w).max(0.0);
    let mut visible = Vec::new();
    let mut used = 0.0_f32;
    for (i, w) in tab_widths.iter().enumerate() {
        if used + *w <= usable || (i == 0 && visible.is_empty() && usable >= 64.0) {
            visible.push(i);
            used += *w;
        }
    }
    if let Some(ai) = active_idx {
        if ai < tab_widths.len() && !visible.contains(&ai) {
            while !visible.is_empty() && used + tab_widths[ai] > usable {
                if let Some(last) = visible.pop() {
                    used -= tab_widths[last];
                }
            }
            visible.push(ai);
            visible.sort_unstable();
        }
    }
    let overflow: Vec<usize> = (0..tab_widths.len()).filter(|i| !visible.contains(i)).collect();
    TabStripLayout {
        visible_indices: visible,
        overflow_indices: overflow,
        drag_reserve: dr,
    }
}

pub fn tab_title_from_prompt(prompt: &str) -> String {
    let compact = prompt
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if compact.chars().count() > 42 {
        format!("{}…", compact.chars().take(42).collect::<String>())
    } else {
        compact
    }
}

/// Deterministic FNV-1a 64-bit hex hash (workspace path -> tab state filename).
pub fn workspace_hash(cwd: &str) -> String {
    let norm = cwd.trim().replace('\\', "/").to_ascii_lowercase();
    let mut h: u64 = 0xcbf29ce484222325;
    for b in norm.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

pub fn tabs_file_path(omo_home: &Path, cwd: &str) -> PathBuf {
    omo_home.join(format!("desktop-tabs-{}.json", workspace_hash(cwd)))
}

fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

pub fn load_workspace_threads(path: &Path) -> Option<WorkspaceThreads> {
    if let Ok(text) = std::fs::read_to_string(path) {
        if let Ok(state) = serde_json::from_str::<WorkspaceThreads>(&text) {
            return Some(state);
        }
    }
    // Recover the previous snapshot if a crash happened between the backup rename and the
    // temp-file rename in `save_workspace_threads_atomic`.
    let bak = backup_path(path);
    let text = std::fs::read_to_string(bak).ok()?;
    serde_json::from_str::<WorkspaceThreads>(&text).ok()
}

/// Crash-atomic workspace tab save using a backup-rename rotation:
/// write temp -> rename existing target to `.bak` -> rename temp to target -> remove `.bak`.
/// On rename failure the `.bak` is restored; `load_workspace_threads` also falls back to
/// `.bak` if the process crashed in the small gap before the temp rename.
pub fn save_workspace_threads_atomic(path: &Path, state: &WorkspaceThreads) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(state).map_err(|e| format!("serialize tabs: {e}"))?;
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    let bak = backup_path(path);
    std::fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    let had_existing = path.exists();
    if had_existing {
        if let Err(e) = std::fs::rename(path, &bak) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("backup rename {}: {e}", path.display()));
        }
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => {
            if had_existing {
                let _ = std::fs::remove_file(&bak);
            }
            Ok(())
        }
        Err(e) => {
            if had_existing {
                let _ = std::fs::rename(&bak, path);
            }
            let _ = std::fs::remove_file(&tmp);
            Err(format!("rename {}: {e}", path.display()))
        }
    }
}

/// Return the clean repository/folder basename for linked-project chips (never leaks full home path).
pub fn project_chip_label(path_or_name: &str) -> String {
    let trimmed = path_or_name.trim().trim_end_matches(|c| c == '/' || c == '\\');
    if trimmed.is_empty() {
        return "workspace".to_string();
    }
    trimmed
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}
