use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    Active,
    Paused,
    Complete,
    #[default]
    Cleared,
}

impl GoalStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            GoalStatus::Active => "active",
            GoalStatus::Paused => "paused",
            GoalStatus::Complete => "complete",
            GoalStatus::Cleared => "cleared",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct GoalState {
    pub objective: Option<String>,
    pub status: GoalStatus,
    pub iterations: u32,
    pub created_at: u64,
    pub updated_at: u64,
    pub completed_at: Option<u64>,
    pub audit_notes: Vec<String>,
}

impl GoalState {
    pub fn set(&mut self, objective: &str) -> String {
        let obj = objective.trim();
        self.objective = Some(obj.to_string());
        self.status = GoalStatus::Active;
        self.iterations = 0;
        self.created_at = crate::util::now_unix();
        self.updated_at = self.created_at;
        self.completed_at = None;
        self.audit_notes.clear();
        format!("Goal set: {obj}")
    }

    pub fn pause(&mut self) -> String {
        if self.objective.is_none() {
            return "No goal to pause.".to_string();
        }
        self.status = GoalStatus::Paused;
        self.updated_at = crate::util::now_unix();
        "Goal paused. Idle continuation is stopped until /goal resume.".to_string()
    }

    pub fn resume(&mut self) -> String {
        if self.objective.is_none() {
            return "No goal to resume; set one with /goal <objective>.".to_string();
        }
        self.status = GoalStatus::Active;
        self.updated_at = crate::util::now_unix();
        "Goal resumed. Idle continuation is active.".to_string()
    }

    pub fn clear(&mut self) -> String {
        self.objective = None;
        self.status = GoalStatus::Cleared;
        self.iterations = 0;
        self.completed_at = None;
        self.updated_at = crate::util::now_unix();
        "Goal cleared.".to_string()
    }

    pub fn complete(&mut self, note: &str) -> String {
        if self.objective.is_none() {
            return "No goal to complete.".to_string();
        }
        self.status = GoalStatus::Complete;
        self.completed_at = Some(crate::util::now_unix());
        self.updated_at = crate::util::now_unix();
        if !note.trim().is_empty() {
            self.audit_notes.push(note.trim().to_string());
        }
        "Goal marked complete after audit.".to_string()
    }

    pub fn is_active(&self) -> bool {
        self.status == GoalStatus::Active && self.objective.is_some()
    }

    pub fn is_paused(&self) -> bool {
        self.status == GoalStatus::Paused && self.objective.is_some()
    }

    pub fn status_line(&self) -> String {
        match &self.objective {
            None => format!("Goal: none (status {})", self.status.as_str()),
            Some(obj) => format!(
                "Goal [{}] iter={}: {}",
                self.status.as_str(),
                self.iterations,
                obj
            ),
        }
    }

    pub fn continuation_prompt(&self) -> Option<String> {
        if !self.is_active() {
            return None;
        }
        let obj = self.objective.as_deref().unwrap_or_default();
        Some(format!(
            "Active goal continuation (iteration {}): {obj}\n\nContinue working toward this goal. Verify each claim on the real surface. When the goal is achieved, call update_goal with status \"complete\" and a short audit note. If you are blocked, state the blocker explicitly.",
            self.iterations
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goal_lifecycle() {
        let mut g = GoalState::default();
        assert!(!g.is_active());
        assert!(g.set("ship it").contains("ship it"));
        assert!(g.is_active());
        assert!(g.continuation_prompt().unwrap().contains("ship it"));
        g.pause();
        assert!(g.is_paused());
        assert!(g.continuation_prompt().is_none());
        g.resume();
        assert!(g.is_active());
        g.complete("verified");
        assert_eq!(g.status, GoalStatus::Complete);
        assert_eq!(g.audit_notes, vec!["verified"]);
        g.clear();
        assert_eq!(g.status, GoalStatus::Cleared);
        assert!(g.objective.is_none());
    }
}
