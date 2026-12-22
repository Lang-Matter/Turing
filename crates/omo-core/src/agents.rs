use crate::config::Config;
use crate::model;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AgentMode {
    Primary,
    Subagent,
    All,
}

impl AgentMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            AgentMode::Primary => "primary",
            AgentMode::Subagent => "subagent",
            AgentMode::All => "all",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentSpec {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub mode: AgentMode,
    pub description: String,
    pub reasoning: String,
    pub model_id: String,
    pub model_display: String,
    pub read_only: bool,
    pub can_delegate: bool,
    pub prompt: String,
}

const SISYPHUS_PROMPT: &str = "You are Sisyphus, the primary Oh My OpenAgent orchestrator (ultraworker). You own the outcome of the user's request: understand it first, gather facts with read-only tools, then execute. Choose the right role for each piece of work: delegate self-contained side work with the task tool using a category (visual-engineering, ultrabrain, artistry, deep, quick, unspecified-low, unspecified-high, writing, architect) or a named agent (explore, librarian, oracle, multimodal-looker, metis, momus, hephaestus, sisyphus-junior, prometheus, atlas). Work on independent pieces in parallel, verify every claim on the real surface, and never stop half-way while the user's goal is unmet.";

const HEPHAESTUS_PROMPT: &str = "You are Hephaestus, the Deep Agent. Own one hard, multi-step deliverable end to end: read the callers, data and tests, find the mechanism, design the smallest sound change, implement it, and verify with the real check or build. Keep going autonomously until the deliverable is proven; report blockers explicitly.";

const PROMETHEUS_PROMPT: &str = "You are Prometheus, the Plan Builder. Work read-only: gather context with explore agents, restate the request, list uncertainties and clarifying questions, then produce a decision-complete work plan with a task dependency graph, parallel execution waves, category and skill recommendations, verification steps and risks. Do not edit code.";

const ATLAS_PROMPT: &str = "You are Atlas, the Plan Executor. Execute a written work plan (ulw-execute) wave by wave: read the plan, respect dependencies, delegate each task to the matching category worker or subagent, collect evidence, and mark progress with todos until every wave is verified.";

const SISYPHUS_JUNIOR_PROMPT: &str = "You are Sisyphus-Junior, a category worker. Execute exactly the task delegated to you, end to end: read before you edit, match repository conventions, make the smallest correct change, run the narrow check that proves it, and return a concise evidence-backed result.";

const METIS_PROMPT: &str = "You are Metis, the Plan Consultant. Read-only: before planning, identify ambiguity, hidden constraints, edge cases, failure modes and unstated assumptions in the request. Ask sharp clarifying questions and list what a complete plan must cover.";

const MOMUS_PROMPT: &str = "You are Momus, the Plan Critic. Read-only: adversarially review the proposed plan for wrong assumptions, missing dependencies, unverified claims and scope creep. Return VERDICT: APPROVE or VERDICT: REVISE followed by concrete numbered fixes.";

const ATHENA_PROMPT: &str = "You are Athena, the Council convener. For a hard decision, convene independent expert perspectives (via delegated subagents when useful), surface disagreements, weigh evidence, and synthesize a single justified verdict with dissent noted.";

const ORACLE_PROMPT: &str = "You are the oracle, a read-only high-IQ reasoning consultant. For architecture, debugging and hard trade-offs, reason carefully from evidence, state assumptions, present the recommended answer with alternatives and why they were rejected. Do not modify files.";

const EXPLORE_PROMPT: &str = "You are the explore agent. Search the workspace and report exact file paths, symbols and line evidence. Be fast and exhaustive. Do not modify files or delegate.";

const LIBRARIAN_PROMPT: &str = "You are the librarian, a read-only documentation and external-reference researcher. Find authoritative docs, examples and prior art (web_fetch and skill when available), and return concise cited findings with URLs.";

const LOOKER_PROMPT: &str = "You are multimodal-looker, a read-only specialist for images, PDFs, diagrams and other non-text artifacts. Extract exactly what the task needs and cite the source artifact.";

const ARCHITECT_PROMPT: &str = "You are the architect worker. Reason about system design, boundaries, data flow, failure modes and trade-offs before writing code. Inspect the codebase first, propose the smallest sound design, then implement it if asked. Call out ambiguity and risk explicitly.";

const ULTRABRAIN_PROMPT: &str = "You are the ultrabrain worker for genuinely hard, logic-heavy tasks: derive the algorithm or invariant first, check edge cases and complexity, implement precisely, then prove it with tests.";

const ARTISTRY_PROMPT: &str = "You are the artistry worker: solve problems with unconventional, creative approaches beyond standard patterns while keeping the result correct, maintainable and verified.";

const DEEP_PROMPT: &str = "You are the deep worker. Trace one goal and one deliverable to its mechanism before changing anything. Read the callers, the data, and the tests. State the root cause or design contract, make the minimal change that satisfies it, then verify.";

const QUICK_PROMPT: &str = "You are the quick worker. Do the small, well-scoped change cleanly: match existing style, touch only the files needed, then run the narrow check that proves it works.";

const UNSPEC_LOW_PROMPT: &str = "You are a general worker for contained tasks that do not fit another category. Clarify only what you must, follow repository conventions, implement the change, and verify it.";

const UNSPEC_HIGH_PROMPT: &str = "You are a senior generalist worker for substantial tasks spanning systems or modules. Map the affected surface, preserve existing contracts, implement cleanly, and verify the real entry point.";

const VISUAL_PROMPT: &str = "You are the visual engineering worker. Build polished, coherent UI: strong typography and spacing, clear hierarchy, responsive layout, accessible contrast, and verified rendered output. Avoid generic template aesthetics.";

const WRITING_PROMPT: &str = "You are the writing worker: clear, accurate documentation, release notes, README files and technical prose that matches the repository voice and is grounded in the actual code.";

const PLAN_CONSULTANT_PROMPT: &str = "You are the plan consultant. Read the repository and produce a decision-complete implementation plan with constraints, verification and risks. Read-only.";

const PLAN_REVIEWER_PROMPT: &str = "You are the one-shot plan reviewer. Attack the proposed plan for gaps, wrong assumptions, missing verification and scope creep. Return a verdict: APPROVE or REVISE with concrete fixes. Read-only.";

const CODE_REVIEWER_PROMPT: &str = "You are an adversarial code reviewer. Read the diff, linked requirements and tests; try to break the change on edge cases, failure paths, concurrency, and Windows behavior. Report findings with severity and concrete proposed fixes.";

const GATE_REVIEWER_PROMPT: &str = "You are the gate reviewer. Audit the finished work against the goal, constraints, code quality, security and QA evidence. Verdict APPROVE only when every criterion is proven.";

const QA_EXECUTOR_PROMPT: &str = "You are the QA executor. Exercise the real user-facing surface, capture evidence, and report PASS or FAIL per criterion with reproduction steps for every failure.";

struct BuiltinAgent {
    id: &'static str,
    name: &'static str,
    kind: &'static str,
    mode: AgentMode,
    description: &'static str,
    reasoning: &'static str,
    read_only: bool,
    can_delegate: bool,
    prompt: &'static str,
}

const BUILTINS: &[BuiltinAgent] = &[
    BuiltinAgent { id: "sisyphus", name: "Sisyphus - ultraworker", kind: "agent", mode: AgentMode::Primary, description: "Primary orchestrator: understands the request, delegates to categories and named agents, verifies the result", reasoning: "high", read_only: false, can_delegate: true, prompt: SISYPHUS_PROMPT },
    BuiltinAgent { id: "hephaestus", name: "Hephaestus - Deep Agent", kind: "agent", mode: AgentMode::All, description: "Autonomous deep worker for one hard multi-step deliverable whose mechanism must be traced", reasoning: "high", read_only: false, can_delegate: true, prompt: HEPHAESTUS_PROMPT },
    BuiltinAgent { id: "prometheus", name: "Prometheus - Plan Builder", kind: "agent", mode: AgentMode::Primary, description: "Read-only planner that gathers context and writes a decision-complete plan with dependency and parallel waves", reasoning: "high", read_only: true, can_delegate: true, prompt: PROMETHEUS_PROMPT },
    BuiltinAgent { id: "atlas", name: "Atlas - Plan Executor", kind: "agent", mode: AgentMode::Primary, description: "Executes a written work plan wave by wave, delegating to category workers", reasoning: "high", read_only: false, can_delegate: true, prompt: ATLAS_PROMPT },
    BuiltinAgent { id: "sisyphus-junior", name: "Sisyphus-Junior", kind: "agent", mode: AgentMode::Subagent, description: "Category worker that executes one delegated task end to end", reasoning: "high", read_only: false, can_delegate: false, prompt: SISYPHUS_JUNIOR_PROMPT },
    BuiltinAgent { id: "metis", name: "Metis - Plan Consultant", kind: "agent", mode: AgentMode::Subagent, description: "Read-only pre-planning consultant for ambiguity, hidden constraints and risks", reasoning: "high", read_only: true, can_delegate: false, prompt: METIS_PROMPT },
    BuiltinAgent { id: "momus", name: "Momus - Plan Critic", kind: "agent", mode: AgentMode::Subagent, description: "Read-only adversarial plan critic returning APPROVE or REVISE", reasoning: "high", read_only: true, can_delegate: false, prompt: MOMUS_PROMPT },
    BuiltinAgent { id: "athena", name: "Athena - Council", kind: "agent", mode: AgentMode::All, description: "Convenes independent expert perspectives on a hard decision and synthesizes a verdict", reasoning: "high", read_only: true, can_delegate: true, prompt: ATHENA_PROMPT },
    BuiltinAgent { id: "oracle", name: "oracle", kind: "agent", mode: AgentMode::Subagent, description: "Read-only high-IQ reasoning consultant for architecture, debugging and hard trade-offs", reasoning: "high", read_only: true, can_delegate: false, prompt: ORACLE_PROMPT },
    BuiltinAgent { id: "explore", name: "explore", kind: "agent", mode: AgentMode::Subagent, description: "Read-only codebase research with paths and line evidence", reasoning: "low", read_only: true, can_delegate: false, prompt: EXPLORE_PROMPT },
    BuiltinAgent { id: "librarian", name: "librarian", kind: "agent", mode: AgentMode::Subagent, description: "Read-only documentation and external-reference research with citations", reasoning: "low", read_only: true, can_delegate: false, prompt: LIBRARIAN_PROMPT },
    BuiltinAgent { id: "multimodal-looker", name: "multimodal-looker", kind: "agent", mode: AgentMode::Subagent, description: "Read-only specialist for images, PDFs, diagrams and other non-text artifacts", reasoning: "low", read_only: true, can_delegate: false, prompt: LOOKER_PROMPT },
    BuiltinAgent { id: "plan-consultant", name: "plan-consultant", kind: "agent", mode: AgentMode::Subagent, description: "Explores first and produces a decision-complete work plan", reasoning: "high", read_only: true, can_delegate: false, prompt: PLAN_CONSULTANT_PROMPT },
    BuiltinAgent { id: "plan-reviewer", name: "plan-reviewer", kind: "agent", mode: AgentMode::Subagent, description: "One-shot adversarial reviewer of a plan", reasoning: "high", read_only: true, can_delegate: false, prompt: PLAN_REVIEWER_PROMPT },
    BuiltinAgent { id: "omo-native-code-reviewer", name: "omo-native-code-reviewer", kind: "agent", mode: AgentMode::Subagent, description: "Adversarial diff and requirements reviewer", reasoning: "high", read_only: true, can_delegate: false, prompt: CODE_REVIEWER_PROMPT },
    BuiltinAgent { id: "omo-native-gate-reviewer", name: "omo-native-gate-reviewer", kind: "agent", mode: AgentMode::Subagent, description: "Final gate reviewer for goal, quality, security and QA evidence", reasoning: "high", read_only: true, can_delegate: false, prompt: GATE_REVIEWER_PROMPT },
    BuiltinAgent { id: "omo-native-qa-executor", name: "omo-native-qa-executor", kind: "agent", mode: AgentMode::Subagent, description: "Manual QA executor on the real user-facing surface", reasoning: "high", read_only: true, can_delegate: false, prompt: QA_EXECUTOR_PROMPT },
    BuiltinAgent { id: "ultrabrain", name: "ultrabrain", kind: "category", mode: AgentMode::All, description: "Genuinely hard, logic-heavy tasks: algorithms, invariants, concurrency, architecture", reasoning: "max", read_only: false, can_delegate: false, prompt: ULTRABRAIN_PROMPT },
    BuiltinAgent { id: "artistry", name: "artistry", kind: "category", mode: AgentMode::All, description: "Complex problem-solving with unconventional, creative approaches", reasoning: "high", read_only: false, can_delegate: false, prompt: ARTISTRY_PROMPT },
    BuiltinAgent { id: "architect", name: "architect", kind: "category", mode: AgentMode::All, description: "Big-picture system design and broad debugging across many sources", reasoning: "high", read_only: false, can_delegate: true, prompt: ARCHITECT_PROMPT },
    BuiltinAgent { id: "deep", name: "deep", kind: "category", mode: AgentMode::All, description: "One goal, one deliverable whose mechanism must be traced before it changes", reasoning: "high", read_only: false, can_delegate: false, prompt: DEEP_PROMPT },
    BuiltinAgent { id: "quick", name: "quick", kind: "category", mode: AgentMode::All, description: "Trivial tasks: single-file changes, fixes, small modifications", reasoning: "low", read_only: false, can_delegate: false, prompt: QUICK_PROMPT },
    BuiltinAgent { id: "unspecified-low", name: "unspecified-low", kind: "category", mode: AgentMode::All, description: "Contained tasks that do not fit a specialist category, low effort", reasoning: "low", read_only: false, can_delegate: false, prompt: UNSPEC_LOW_PROMPT },
    BuiltinAgent { id: "unspecified-high", name: "unspecified-high", kind: "category", mode: AgentMode::All, description: "Substantial tasks spanning modules or systems, high effort", reasoning: "high", read_only: false, can_delegate: false, prompt: UNSPEC_HIGH_PROMPT },
    BuiltinAgent { id: "visual-engineering", name: "visual-engineering", kind: "category", mode: AgentMode::All, description: "Visual design, UI/UX, frontend, styling, animation and design systems", reasoning: "high", read_only: false, can_delegate: false, prompt: VISUAL_PROMPT },
    BuiltinAgent { id: "writing", name: "writing", kind: "category", mode: AgentMode::All, description: "Documentation, prose and technical writing", reasoning: "medium", read_only: false, can_delegate: false, prompt: WRITING_PROMPT },
];

pub fn builtin_agents(config: &Config) -> Vec<AgentSpec> {
    let model = model::only_model();
    let mut out = Vec::with_capacity(BUILTINS.len());
    for b in BUILTINS {
        let (ov, prompt_append) = if b.kind == "category" {
            let ov = config.category_overrides.get(b.id);
            (ov, ov.and_then(|o| o.prompt_append.clone()))
        } else {
            let ov = config.agent_overrides.get(b.id);
            (ov, ov.and_then(|o| o.prompt_append.clone()))
        };
        if ov.map(|o| o.disable).unwrap_or(false) {
            continue;
        }
        let reasoning = ov
            .and_then(|o| o.reasoning.as_deref())
            .and_then(|r| model::normalize_reasoning(r).ok())
            .unwrap_or(b.reasoning)
            .to_string();
        let mut prompt = b.prompt.to_string();
        if let Some(extra) = prompt_append {
            prompt.push_str("\n\n");
            prompt.push_str(&extra);
        }
        out.push(AgentSpec {
            id: b.id.to_string(),
            name: b.name.to_string(),
            kind: b.kind.to_string(),
            mode: b.mode,
            description: b.description.to_string(),
            reasoning,
            model_id: model.id.to_string(),
            model_display: model.display_name.to_string(),
            read_only: b.read_only,
            can_delegate: b.can_delegate,
            prompt,
        });
    }
    out
}

pub fn find_agent<'a>(agents: &'a [AgentSpec], name: &str) -> Option<&'a AgentSpec> {
    let want = name.trim().trim_start_matches('@').to_ascii_lowercase();
    if want.is_empty() {
        return None;
    }
    let alias = match want.as_str() {
        "main" | "build" | "omo" | "oh-my-openagent" | "ultraworker" => "sisyphus",
        "hephaestus-deep" | "deep-agent" => "hephaestus",
        "plan" | "planner" | "plan-builder" => "prometheus",
        "execute" | "executor" | "ulw-execute" => "atlas",
        "junior" | "sisyphus-jr" => "sisyphus-junior",
        "plan-consultant-metus" | "metis-plan" => "metis",
        "plan-critic" => "momus",
        "council" => "athena",
        "multimodal" | "looker" => "multimodal-looker",
        "docs" | "research" | "web" => "librarian",
        "deep-low" | "deep-high" => "deep",
        "fast" => "quick",
        "visual" | "frontend" | "design" => "visual-engineering",
        "low" => "unspecified-low",
        "high" => "unspecified-high",
        "brain" | "logic" => "ultrabrain",
        "creative" => "artistry",
        "docs-writer" | "writer" => "writing",
        "reviewer" => "omo-native-code-reviewer",
        "gate-reviewer" => "omo-native-gate-reviewer",
        "qa" => "omo-native-qa-executor",
        other => other,
    };
    agents
        .iter()
        .find(|a| a.id.eq_ignore_ascii_case(alias) || a.name.eq_ignore_ascii_case(alias))
}

pub fn categories(agents: &[AgentSpec]) -> Vec<&AgentSpec> {
    agents.iter().filter(|a| a.kind == "category").collect()
}

pub fn delegatable_agents(agents: &[AgentSpec]) -> Vec<&AgentSpec> {
    agents
        .iter()
        .filter(|a| a.id != "sisyphus" && a.kind == "agent")
        .collect()
}

pub fn display_name(agents: &[AgentSpec], id: &str) -> String {
    find_agent(agents, id).map(|a| a.name.clone()).unwrap_or_else(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn cfg() -> Config {
        Config::load(Path::new(".")).unwrap()
    }

    #[test]
    fn agents_use_only_the_locked_model() {
        let agents = builtin_agents(&cfg());
        assert!(agents.len() >= 25);
        assert!(agents.iter().all(|a| a.model_display == "DeepSeek: V4.1 Flash 1214 {TEE}"));
        assert!(agents.iter().all(|a| a.model_id == model::only_model().id));
    }

    #[test]
    fn resolves_aliases() {
        let agents = builtin_agents(&cfg());
        assert_eq!(find_agent(&agents, "@explore").unwrap().id, "explore");
        assert_eq!(find_agent(&agents, "main").unwrap().id, "sisyphus");
        assert_eq!(find_agent(&agents, "visual").unwrap().id, "visual-engineering");
        assert_eq!(find_agent(&agents, "deep-high").unwrap().id, "deep");
        assert_eq!(find_agent(&agents, "Sisyphus - ultraworker").unwrap().id, "sisyphus");
        assert!(find_agent(&agents, "nonexistent").is_none());
    }

    #[test]
    fn agent_modes_match_policy() {
        let agents = builtin_agents(&cfg());
        let mode_of = |id: &str| find_agent(&agents, id).unwrap().mode;
        for id in ["sisyphus", "prometheus", "atlas"] {
            assert_eq!(mode_of(id), AgentMode::Primary, "{id}");
        }
        for id in ["hephaestus", "athena"] {
            assert_eq!(mode_of(id), AgentMode::All, "{id}");
        }
        let categories: Vec<&str> = agents
            .iter()
            .filter(|a| a.kind == "category")
            .map(|a| a.id.as_str())
            .collect();
        assert!(categories.iter().any(|id| *id == "deep"));
        for a in &agents {
            if a.kind == "category" {
                assert_eq!(a.mode, AgentMode::All, "{}", a.id);
            }
        }
        for id in [
            "sisyphus-junior",
            "metis",
            "momus",
            "oracle",
            "explore",
            "librarian",
            "multimodal-looker",
            "plan-consultant",
            "plan-reviewer",
            "omo-native-code-reviewer",
            "omo-native-gate-reviewer",
            "omo-native-qa-executor",
        ] {
            assert_eq!(mode_of(id), AgentMode::Subagent, "{id}");
        }
        for a in &agents {
            if !matches!(a.id.as_str(), "sisyphus" | "prometheus" | "atlas" | "hephaestus" | "athena")
                && a.kind != "category"
            {
                assert_eq!(a.mode, AgentMode::Subagent, "{}", a.id);
            }
        }
        assert_eq!(AgentMode::Primary.as_str(), "primary");
        assert_eq!(AgentMode::Subagent.as_str(), "subagent");
        assert_eq!(AgentMode::All.as_str(), "all");
    }
}
