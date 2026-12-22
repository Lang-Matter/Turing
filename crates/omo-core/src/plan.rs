use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlanStep {
    pub index: usize,
    pub text: String,
    pub done: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkPlan {
    pub name: String,
    pub path: String,
    pub title: String,
    pub steps: Vec<PlanStep>,
    pub raw: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Boulder {
    pub plan_name: Option<String>,
    pub step: usize,
    pub status: String,
    pub updated_at: u64,
}

pub fn parse_plan(name: &str, path: &str, content: &str) -> WorkPlan {
    let mut title = name.to_string();
    let mut steps = Vec::new();
    let mut index = 0usize;
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("# ") {
            if steps.is_empty() {
                title = rest.trim().to_string();
            }
            continue;
        }
        let (done, text) = if let Some(rest) = trimmed.strip_prefix("- [x]").or_else(|| trimmed.strip_prefix("- [X]")) {
            (true, rest.trim())
        } else if let Some(rest) = trimmed.strip_prefix("- [ ]") {
            (false, rest.trim())
        } else if let Some(rest) = trimmed.strip_prefix("* [ ]") {
            (false, rest.trim())
        } else {
            continue;
        };
        if !text.is_empty() {
            index += 1;
            steps.push(PlanStep {
                index,
                text: text.to_string(),
                done,
            });
        }
    }
    WorkPlan {
        name: name.to_string(),
        path: path.to_string(),
        title,
        steps,
        raw: content.to_string(),
    }
}

pub fn plans_dir(cwd: &Path) -> PathBuf {
    cwd.join(".omo").join("plans")
}

pub fn list_plans(cwd: &Path) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(entries) = std::fs::read_dir(plans_dir(cwd)) {
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("md") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    names.push(stem.to_string());
                }
            }
        }
    }
    names.sort();
    names
}

fn valid_plan_name(name: &str) -> bool {
    !name.is_empty()
        && name != "_index"
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.chars().any(|c| c.is_control())
}

pub fn load_plan(cwd: &Path, name: Option<&str>) -> Result<WorkPlan, String> {
    let dir = plans_dir(cwd);
    let selected = match name {
        Some(n) if !n.trim().is_empty() => {
            let requested = n.trim();
            if !valid_plan_name(requested) {
                return Err(format!("invalid plan name '{requested}'"));
            }
            let candidate = dir.join(format!("{requested}.md"));
            if candidate.is_file() {
                candidate
            } else {
                let candidate = dir.join(requested);
                if candidate.is_file() {
                    candidate
                } else {
                    return Err(format!(
                        "plan '{}' not found in {}. Available: {}",
                        n,
                        dir.display(),
                        list_plans(cwd).join(", ")
                    ));
                }
            }
        }
        _ => {
            let names = list_plans(cwd);
            let latest = names
                .last()
                .ok_or_else(|| format!("no plans found in {}", dir.display()))?;
            dir.join(format!("{latest}.md"))
        }
    };
    let content = std::fs::read_to_string(&selected)
        .map_err(|e| format!("read {}: {e}", selected.display()))?;
    let stem = selected
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("plan");
    Ok(parse_plan(stem, &selected.display().to_string(), &content))
}

fn boulder_path(cwd: &Path) -> PathBuf {
    cwd.join(".omo").join("boulder.json")
}

pub fn load_boulder(cwd: &Path) -> Boulder {
    std::fs::read_to_string(boulder_path(cwd))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_boulder(cwd: &Path, boulder: &Boulder) -> Result<(), String> {
    let path = boulder_path(cwd);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    std::fs::write(
        &path,
        serde_json::to_string_pretty(boulder).unwrap_or_default(),
    )
    .map_err(|e| format!("write {}: {e}", path.display()))
}

pub fn clear_boulder(cwd: &Path) -> bool {
    std::fs::remove_file(boulder_path(cwd)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_loads_plans() {
        let content = "# Rust Port Plan\n\n- [x] Step one\n- [ ] Step two\n- [ ] Step three\n";
        let plan = parse_plan("rust", "rust.md", content);
        assert_eq!(plan.title, "Rust Port Plan");
        assert_eq!(plan.steps.len(), 3);
        assert!(plan.steps[0].done);
        assert!(!plan.steps[1].done);

        let dir = std::env::temp_dir().join(format!("omo-plan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(plans_dir(&dir)).unwrap();
        std::fs::write(plans_dir(&dir).join("rust.md"), content).unwrap();
        let loaded = load_plan(&dir, Some("rust")).unwrap();
        assert_eq!(loaded.steps.len(), 3);
        assert_eq!(list_plans(&dir), vec!["rust"]);
        let outside = dir.join("outside.md");
        std::fs::write(&outside, content).unwrap();
        for bad in ["../outside", "..", "a/b", "a\\b", "_index", "bad\u{0007}name"] {
            assert!(load_plan(&dir, Some(bad)).is_err(), "accepted traversal plan name {bad:?}");
        }
        let b = Boulder { plan_name: Some("rust".into()), step: 2, status: "in_progress".into(), updated_at: 1 };
        save_boulder(&dir, &b).unwrap();
        assert_eq!(load_boulder(&dir).step, 2);
        assert!(clear_boulder(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
