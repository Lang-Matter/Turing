#![windows_subsystem = "windows"]

mod icons;
mod theme;
mod turn;
mod widgets;
use theme::{pal, rgb, Pal};
use widgets::*;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Frame, Layout, Margin,
    Pos2, Rect, ResizeDirection, RichText, Sense, Stroke, StrokeKind, TextStyle, Vec2,
};
use egui::ViewportCommand;
use icons::IconSet;
use omo_agent::app::{AgentEvent, App, SessionPick, SubagentRun};
use omo_agent::provider::ChatProvider;
use omo_core::agents::AgentSpec;
use omo_core::model;
use omo_core::moore::{SupportAlert, Transition};
use omo_core::plugins::PluginKind;
use omo_core::session::{ChatMessage, SessionSummary};
use omo_core::slash;
use omo_core::{APP_NAME, APP_TAGLINE, APP_VERSION};
use omo_desktop::contrast::redact_sensitive_preview;
use omo_desktop::layout::{clamp_popover, composer_model_width, modal_bounds, right_panel_width, ViewportClass};
use omo_desktop::markdown::MarkdownCache;
use omo_desktop::tabs::{
    load_workspace_threads, project_chip_label, save_workspace_threads_atomic, tab_strip_layout,
    CloseOutcome, WorkspaceThreads,
};
use omo_desktop::threads::{
    build_subagent_tree, effective_indent_px, flatten_subagent_tree_with_chains,
    format_handoff_prompt, load_session_thread_meta, max_visual_depth,
    parse_nested_subagent_preview, queued_follow_up_for_route, resolve_composer_route,
    save_session_thread_meta, search_workspace, slash_target_session, ComposerRoute, HarnessKind,
    OptimisticReply, QueuedFollowUp, ReplyTarget, SearchHit, SearchSessionItem, SearchSubagentItem,
    SubagentInput, SubagentNode, ThreadTreeCache, META_THREAD_ID,
};
use omo_desktop::ui_state::{
    resolve_esc, tool_node_key, ErrorBannerState, EscAction, EscSnapshot, LiveSegment,
    LiveSubagentRegistry,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;

const MODEL_LABEL: &str = "DeepSeek: V4.1 Flash 1214 {TEE}";

struct PluginView {
    id: String,
    name: String,
    kind: PluginKind,
    category: String,
    description: String,
    enabled: bool,
}

struct Snapshot {
    theme: String,
    session_id: String,
    session_title: String,
    messages: Vec<ChatMessage>,
    goal_line: String,
    goal_active: bool,
    goal_paused: bool,
    moore_state: String,
    moore_output: String,
    moore_events: u64,
    moore_frozen: bool,
    moore_snapshots: usize,
    moore_transitions: Vec<String>,
    moore_alerts: Vec<SupportAlert>,
    moore_mermaid: String,
    moore_dot: String,
    agents: Vec<AgentSpec>,
    active_agent: String,
    reasoning: String,
    plugins: Vec<PluginView>,
    enabled_tools: usize,
    sessions: Vec<SessionSummary>,
    credential_label: String,
    status_lines: Vec<String>,
    doctor_lines: Vec<String>,
    last_usage: String,
    telemetry_summary: String,
    hook_summary: String,
    recent_hooks: Vec<omo_core::hooks::HookExecutionRecord>,
    env_status: Vec<omo_core::config::EnvVarStatus>,
    model_display: String,
    model_id: String,
    subagents: Vec<SubagentRun>,
    effort_policy: String,
    last_effort: String,
    active_agent_name: String,
    tokens_est: usize,
    compaction_line: String,
    loop_line: String,
}

fn format_moore_transition(t: &Transition) -> String {
    let mut line = format!(
        "#{} {} --{}--> {} ({})",
        t.seq,
        t.from.as_str(),
        t.event,
        t.to.as_str(),
        t.output
    );
    if t.parent_session_id.is_some() || t.subagent_run_id.is_some() {
        let mut parts: Vec<String> = Vec::new();
        if let Some(thread) = &t.thread_id {
            parts.push(format!("thread={thread}"));
        }
        if let Some(parent) = &t.parent_session_id {
            let mut p = format!("parent={parent}");
            if let Some(seq) = t.parent_seq {
                p.push_str(&format!("#{seq}"));
            }
            parts.push(p);
        }
        if let Some(run) = &t.subagent_run_id {
            parts.push(format!("run={run}"));
        }
        line.push_str(&format!(" [{}]", parts.join(" ")));
    }
    line
}

fn build_snapshot(app: &App) -> Snapshot {
    let transitions: Vec<String> = app
        .session
        .automaton
        .recent(10)
        .into_iter()
        .map(format_moore_transition)
        .collect();
    let plugins = app
        .plugins
        .specs
        .iter()
        .map(|p| PluginView {
            id: p.id.clone(),
            name: p.name.clone(),
            kind: p.kind,
            category: p.category.clone(),
            description: p.description.clone(),
            enabled: app.plugins.is_enabled(&p.id),
        })
        .collect();
    let sessions = app.store.list();
    let m = model::only_model();
    Snapshot {
        theme: app.theme.clone(),
        session_id: app.session.id.clone(),
        session_title: app.session.title.clone(),
        messages: app.session.messages.clone(),
        goal_line: app.session.goal.status_line(),
        goal_active: app.session.goal.is_active(),
        goal_paused: app.session.goal.is_paused(),
        moore_state: app.session.automaton.state.as_str().to_string(),
        moore_output: app.session.automaton.state.output().to_string(),
        moore_events: app.session.automaton.event_count,
        moore_frozen: app.session.automaton.frozen,
        moore_snapshots: app.session.automaton.snapshots.len(),
        moore_transitions: transitions,
        moore_alerts: app
            .session
            .trigger_state
            .open_alerts()
            .into_iter()
            .cloned()
            .collect(),
        moore_mermaid: app.session.automaton.mermaid(),
        moore_dot: app.session.automaton.dot(),
        agents: app.agents.clone(),
        active_agent: app.session.active_agent.clone(),
        reasoning: app.session.reasoning.clone(),
        plugins,
        enabled_tools: app.plugins.enabled_tools().len(),
        sessions,
        credential_label: app.credential_label(),
        status_lines: app.status_report(),
        doctor_lines: app.doctor_report(),
        last_usage: if app.last_usage.total_tokens > 0
            || app.last_usage.prompt_tokens > 0
            || app.last_usage.completion_tokens > 0
        {
            format!(
                "{} in / {} out ({} total)",
                app.last_usage.prompt_tokens,
                app.last_usage.completion_tokens,
                app.last_usage.total_tokens
            )
        } else {
            "—".to_string()
        },
        telemetry_summary: omo_core::logging::telemetry_summary().summary_line(),
        hook_summary: format!(
            "{} configured · {}",
            app.config.hooks.rule_count(),
            app.hook_log.summary_line()
        ),
        recent_hooks: app.hook_log.recent(12),
        env_status: omo_core::config::harness_env_report(),
        model_display: m.display_name.to_string(),
        model_id: m.id.to_string(),
        subagents: app.subagents.clone(),
        effort_policy: app.effort_policy(),
        last_effort: app.session.meta.get("last_effort").cloned().unwrap_or_else(|| app.session.reasoning.clone()),
        active_agent_name: omo_core::agents::display_name(&app.agents, &app.session.active_agent),
        tokens_est: app.session.estimate_tokens(),
        compaction_line: {
            let (en, pct, keep, maxm) = app.compaction_settings();
            format!(
                "autocompact {} · {}% · keep {} · max {} msgs · {} compaction(s)",
                if en { "on" } else { "off" },
                pct,
                keep,
                maxm,
                app.session.meta.get("compaction_count").map(String::as_str).unwrap_or("0")
            )
        },
        loop_line: format!(
            "goal loop {} · max {} · {}",
            if app.goal_loop_enabled() { "on" } else { "off" },
            app.goal_max_iterations(),
            app.session.goal.status_line()
        ),
    }
}

enum WorkerMsg {
    Event(AgentEvent),
    Done(Box<App>, Result<String, String>),
}

enum WorkerJob {
    Turn { prompt: String, retry: bool },
    Subagent { agent: String, prompt: String },
    SubagentFollowUp { child_session_id: String, agent: String, prompt: String },
    Compact { keep: Option<usize> },
}

struct RunState {
    rx: Receiver<WorkerMsg>,
    cancel: Arc<AtomicBool>,
    started: std::time::Instant,
    status: String,
    title: String,
    live_stream: String,
    live_tool: Option<(String, String)>,
    live_segments: Vec<LiveSegment>,
    prompt: Option<String>,
    harness: HarnessKind,
}

/// Cached on-disk metadata for a persisted Depth-0 root session (child sessions cache `None`).
#[derive(Clone, Debug)]
struct CachedDiskSession {
    thread_id: Option<String>,
    thread_title: Option<String>,
    root_order: u64,
    harness: HarnessKind,
    title: String,
    messages: usize,
    blank_only: bool,
}


struct MailboxCache {
    fetched_at: std::time::Instant,
    filter_key: String,
    inbox: Vec<omo_core::mailbox::MailboxEnvelope>,
    outbox: Vec<omo_core::mailbox::MailboxEnvelope>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Moore,
    Subagents,
    Mailbox,
    Plugins,
    Inspector,
}

impl RightTab {
    fn label(self) -> &'static str {
        match self {
            RightTab::Moore => "Moore Automaton",
            RightTab::Subagents => "Subagents",
            RightTab::Mailbox => "Mailbox",
            RightTab::Plugins => "Plugins",
            RightTab::Inspector => "Inspector",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            RightTab::Moore => "outline-brain",
            RightTab::Subagents => "prompt",
            RightTab::Mailbox => "outline-share",
            RightTab::Plugins => "puzzle",
            RightTab::Inspector => "info-filled",
        }
    }
}

#[derive(Clone)]
enum UiAction {
    OpenSearch,
    NewThread,
    SelectThread(String),
    CloseThread(String),
    TogglePinThread(String),
    FocusSession(String),
    SetReply(ReplyTarget),
    ClearReply,
    Stop,
    DispatchNextQueued,
    JumpLatest,
    ConfirmClear,
    ConfirmQuit,
    Slash(String),
    Prompt(String),
    SetInput(String),
    ShowHelp(bool),
    Close,
    ToggleRight,
    Theme(&'static str),
}

struct OmoDesktopApp {
    apps: HashMap<String, App>,
    active: String,
    runs: HashMap<String, RunState>,
    queued_by: HashMap<String, Vec<QueuedFollowUp>>,
    snapshot: Option<Snapshot>,
    init_error: Option<String>,
    input: String,
    events: Vec<String>,
    events_by: HashMap<String, Vec<String>>,
    drafts: HashMap<String, String>,
    last_status: HashMap<String, String>,
    session_last: HashMap<String, (Option<String>, Option<String>)>,
    unread: HashSet<String>,
    live_registry: LiveSubagentRegistry,
    status: String,
    icons: IconSet,
    workspace_threads: WorkspaceThreads,
    tabs_path: PathBuf,
    overflow_menu_open: bool,
    overflow_menu_anchor: Pos2,
    tab_context_open: Option<(String, Pos2)>,
    adding_project: bool,
    focus_project_input: bool,
    project_draft: String,
    reply_target: Option<ReplyTarget>,
    optimistic_replies: Vec<OptimisticReply>,
    expanded_sessions: HashSet<String>,
    collapsed_subagents: HashSet<String>,
    tree_cache: ThreadTreeCache,
    root_order_seq: u64,
    right_open: bool,
    right_tab: RightTab,
    menu_open: bool,
    menu_anchor: Pos2,
    session_menu_open: bool,
    session_menu_anchor: Pos2,
    search_open: bool,
    search_query: String,
    search_index: usize,
    show_diagram: bool,
    show_help: bool,
    focus_composer: bool,
    error_state: ErrorBannerState,
    follow: bool,
    jump_to_latest: bool,
    allow_close: bool,
    focus_search: bool,
    slash_index: usize,
    slash_dismissed: String,
    composer_rect: Rect,
    applied_theme: String,
    expanded_tools: HashSet<String>,
    expanded_thinks: HashSet<String>,
    md_cache: MarkdownCache,
    session_meta_cache: HashMap<String, (u64, bool)>,
    disk_session_cache: HashMap<String, (u64, Option<CachedDiskSession>)>,
    thread_session_index: HashMap<String, Vec<String>>,
    toast: Option<(String, std::time::Instant)>,
    theme_override: Option<String>,
    menu_index: usize,
    session_menu_index: usize,
    pending_confirm: Option<(String, UiAction)>,
    narrow_right_open: bool,
    core_expanded: bool,
    subagent_expanded: Option<String>,
    mailbox_show_outbox: bool,
    mailbox_filter_harness: String,
    mailbox_to_harness: String,
    mailbox_to_actor: String,
    mailbox_topic: String,
    mailbox_body: String,
    mailbox_reply_to: Option<String>,
    mailbox_cache: Option<MailboxCache>,
    connect_open: bool,
    connect_provider: usize,
    connect_key: String,
    connect_status: Option<String>,
    focus_connect_key: bool,
    agent_menu_open: bool,
    agent_menu_anchor: Pos2,
    agent_menu_index: usize,
}

fn max_persisted_root_order(store: &omo_core::session::SessionStore) -> u64 {
    let mut max = 0u64;
    for summary in store.list() {
        if summary.id.is_empty() {
            continue;
        }
        if let Ok(session) = store.load(&summary.id) {
            if session.parent_id.is_none() {
                max = max.max(load_session_thread_meta(&session.meta).root_order);
            }
        }
    }
    max
}

fn workspace_arg() -> PathBuf {
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--cwd" | "--workspace" => {
                if let Some(v) = args.get(i + 1) {
                    return PathBuf::from(v);
                }
            }
            "--version" | "-v" => {
                println!("omo-desktop {} — model {}", APP_VERSION, MODEL_LABEL);
                std::process::exit(0);
            }
            "--help" | "-h" => {
                println!("{APP_NAME} Desktop {APP_VERSION} — {APP_TAGLINE}");
                println!("Usage: omo-desktop [--cwd <workspace>]");
                std::process::exit(0);
            }
            _ => {}
        }
        i += 1;
    }
    if let Ok(v) = std::env::var("OMO_WORKSPACE") {
        if !v.trim().is_empty() {
            return PathBuf::from(v);
        }
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if cwd.join("Cargo.toml").is_file() || cwd.join("AGENTS.md").is_file() || cwd.join("opencode").is_dir() {
        return cwd;
    }
    omo_core::config::home_dir()
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("inter".to_owned(), std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../assets/fonts/InterVariable.ttf"))));
    fonts.font_data.insert("inter-med".to_owned(), std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../assets/fonts/Inter-530.ttf"))));
    fonts.font_data.insert("inter-bold".to_owned(), std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../assets/fonts/Inter-670.ttf"))));
    fonts.font_data.insert("open-mono".to_owned(), std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../assets/fonts/OpenMono-Regular.ttf"))));
    fonts.font_data.insert("open-mono-bold".to_owned(), std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../assets/fonts/OpenMono-Bold.ttf"))));
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "inter".to_owned());
    fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "open-mono".to_owned());
    let med = fonts.families.entry(FontFamily::Name("med".into())).or_default();
    med.push("inter-med".to_owned());
    med.push("inter".to_owned());
    med.push("open-mono".to_owned());
    let bold = fonts.families.entry(FontFamily::Name("bold".into())).or_default();
    bold.push("inter-bold".to_owned());
    bold.push("inter".to_owned());
    bold.push("open-mono".to_owned());
    let monob = fonts.families.entry(FontFamily::Name("monob".into())).or_default();
    monob.push("open-mono-bold".to_owned());
    monob.push("open-mono".to_owned());
    monob.push("inter".to_owned());
    ctx.set_fonts(fonts);
}

fn apply_style(ctx: &egui::Context, p: &Pal) {
    let mut v = if p.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.dark_mode = p.dark;
    v.panel_fill = p.page;
    v.window_fill = p.panel;
    v.extreme_bg_color = p.code_bg;
    v.faint_bg_color = p.card;
    v.override_text_color = Some(p.text);
    v.selection.bg_fill = p.selection;
    v.hyperlink_color = p.accent;
    v.window_stroke = Stroke::new(1.0_f32, p.border);
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(12);
    v.window_shadow = egui::epaint::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: p.shadow,
    };
    v.popup_shadow = v.window_shadow;
    v.widgets.inactive.bg_fill = p.panel;
    v.widgets.inactive.weak_bg_fill = p.panel;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.hovered.bg_fill = p.panel_hover;
    v.widgets.hovered.weak_bg_fill = p.panel_hover;
    v.widgets.active.bg_fill = p.card;
    v.widgets.noninteractive.bg_stroke = Stroke::NONE;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border_weak);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_base);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.text);
    v.widgets.inactive.corner_radius = CornerRadius::same(8);
    v.widgets.hovered.corner_radius = CornerRadius::same(8);
    v.widgets.active.corner_radius = CornerRadius::same(8);
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(8.0, 4.0);
        s.spacing.interact_size = Vec2::new(28.0, 28.0);
        let mut scroll = egui::style::ScrollStyle::thin();
        scroll.foreground_color = true;
        scroll.floating = true;
        scroll.bar_width = 6.0;
        scroll.floating_allocated_width = 10.0;
        s.spacing.scroll = scroll;
        s.text_styles
            .insert(TextStyle::Body, FontId::new(14.0, FontFamily::Proportional));
        s.text_styles
            .insert(TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace));
        s.text_styles
            .insert(TextStyle::Button, FontId::new(13.0, FontFamily::Proportional));
        s.text_styles
            .insert(TextStyle::Small, FontId::new(11.5, FontFamily::Proportional));
    });
}

fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

fn prop(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

fn med(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("med".into()))
}

fn monob(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("monob".into()))
}

fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

fn first_chars(text: &str, max: usize) -> String {
    let one: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let compact = one.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() > max {
        format!("{}…", compact.chars().take(max).collect::<String>())
    } else {
        compact
    }
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn effort_label(level: &str) -> String {
    match level {
        "auto" => "Auto".to_string(),
        "xhigh" => "XHigh".to_string(),
        "high" => "High".to_string(),
        "medium" => "Medium".to_string(),
        "low" => "Low".to_string(),
        "max" => "Max".to_string(),
        "off" => "Off".to_string(),
        other => other.to_string(),
    }
}

impl OmoDesktopApp {
    fn new(cwd: PathBuf, ctx: &egui::Context) -> Self {
        setup_fonts(ctx);
        let mut events = Vec::new();
        let omo_home = omo_core::config::OmoPaths::discover(&cwd).home;
        let tabs_path = omo_desktop::tabs::tabs_file_path(&omo_home, &cwd.display().to_string());
        let default_proj = Some(project_chip_label(&cwd.display().to_string()));
        match App::new(&cwd) {
            Ok(mut app) => {
                let now = omo_core::util::now_unix();
                let saved_tabs = load_workspace_threads(&tabs_path);
                let had_saved_tabs = saved_tabs.is_some();
                let mut workspace_threads = saved_tabs.unwrap_or_else(|| {
                    WorkspaceThreads::new_with_blank(omo_core::util::unique_id("thr"), default_proj.clone(), now)
                });
                let active_tid = {
                    let fallback = omo_core::util::unique_id("thr");
                    workspace_threads.ensure_active_thread(&fallback, now)
                };
                if app.session.meta.get(META_THREAD_ID).is_none() {
                    let t_title = workspace_threads.get(&active_tid).map(|t| t.title.clone()).unwrap_or_else(|| "New thread".into());
                    let harness = HarnessKind::from_meta(&app.session.meta);
                    let seed_order = max_persisted_root_order(&app.store);
                    save_session_thread_meta(&mut app.session.meta, &active_tid, &t_title, seed_order.saturating_add(1), harness);
                    let _ = app.save();
                } else if let Some(tid) = app.session.meta.get(META_THREAD_ID).cloned() {
                    let stitle = if app.session.title == "New session" { None } else { Some(app.session.title.as_str()) };
                    if had_saved_tabs {
                        // Never flip open/active_thread_id on startup: only backfill missing metadata.
                        if !workspace_threads.backfill_thread_meta(&tid, stitle, default_proj.as_deref(), now)
                        {
                            // Resumed session belongs to a Thread absent from the saved tab list;
                            // register it open without hijacking the saved active Thread.
                            workspace_threads.attach_thread_without_activating(
                                &tid,
                                stitle,
                                default_proj.as_deref(),
                                now,
                            );
                        }
                    } else {
                        // No saved tab state to preserve: resume into the session's own Thread.
                        workspace_threads = WorkspaceThreads::new_with_blank(tid.clone(), default_proj.clone(), now);
                        workspace_threads.backfill_thread_meta(&tid, stitle, default_proj.as_deref(), now);
                    }
                }
                let _ = save_workspace_threads_atomic(&tabs_path, &workspace_threads);
                let snap = build_snapshot(&app);
                events.push(format!(
                    "{APP_NAME} {APP_VERSION} ready — model {} (only model)",
                    MODEL_LABEL
                ));
                events.push(format!(
                    "Session {} loaded with {}. Type /help for commands.",
                    snap.session_id,
                    plural(snap.messages.len(), "message")
                ));
                if !app.credential.is_some() {
                    events.push("WARNING: OpenRouter key not found. Set OPENROUTER_API_KEY or sign in with OmO Native.".to_string());
                }
                let sid = app.session.id.clone();
                let mut expanded_sessions = HashSet::new();
                expanded_sessions.insert(sid.clone());
                let mut session_meta_cache = HashMap::new();
                session_meta_cache.insert(sid.clone(), (app.session.updated_at, app.session.parent_id.is_some()));
                let mut apps = HashMap::new();
                apps.insert(sid.clone(), app);
                let mut this = Self {
                    apps,
                    active: sid,
                    runs: HashMap::new(),
                    queued_by: HashMap::new(),
                    snapshot: Some(snap),
                    init_error: None,
                    input: String::new(),
                    events,
                    events_by: HashMap::new(),
                    drafts: HashMap::new(),
                    last_status: HashMap::new(),
                    session_last: HashMap::new(),
                    unread: HashSet::new(),
                    live_registry: LiveSubagentRegistry::new(),
                    status: "Ready".to_string(),
                    icons: IconSet::new(),
                    workspace_threads,
                    tabs_path,
                    overflow_menu_open: false,
                    overflow_menu_anchor: Pos2::new(400.0, 44.0),
                    tab_context_open: None,
                    adding_project: false,
                    focus_project_input: false,
                    project_draft: String::new(),
                    reply_target: None,
                    optimistic_replies: Vec::new(),
                    expanded_sessions,
                    collapsed_subagents: HashSet::new(),
                    tree_cache: ThreadTreeCache::new(),
                    root_order_seq: 1,
                    right_open: true,
                    right_tab: RightTab::Moore,
                    menu_open: false,
                    menu_anchor: Pos2::new(12.0, 40.0),
                    session_menu_open: false,
                    session_menu_anchor: Pos2::new(600.0, 80.0),
                    search_open: false,
                    search_query: String::new(),
                    search_index: 0,
                    show_diagram: false,
                    show_help: false,
                    focus_composer: false,
                    error_state: ErrorBannerState::none(),
                    follow: true,
                    jump_to_latest: false,
                    allow_close: false,
                    focus_search: false,
                    slash_index: 0,
                    slash_dismissed: String::new(),
                    composer_rect: Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 90.0)),
                    applied_theme: String::new(),
                    expanded_tools: HashSet::new(),
                    expanded_thinks: HashSet::new(),
                    md_cache: MarkdownCache::default(),
                    session_meta_cache,
                    disk_session_cache: HashMap::new(),
                    thread_session_index: HashMap::new(),
                    toast: None,
                    theme_override: None,
                    menu_index: 0,
                    session_menu_index: 0,
                    pending_confirm: None,
                    narrow_right_open: false,
                    core_expanded: false,
                    subagent_expanded: None,
                    mailbox_show_outbox: false,
                    mailbox_filter_harness: String::new(),
                    mailbox_to_harness: "moorefsm".to_string(),
                    mailbox_to_actor: String::new(),
                    mailbox_topic: String::new(),
                    mailbox_body: String::new(),
                    mailbox_reply_to: None,
                    mailbox_cache: None,
                    connect_open: false,
                    connect_provider: 0,
                    connect_key: String::new(),
                    connect_status: None,
                    focus_connect_key: false,
                    agent_menu_open: false,
                    agent_menu_anchor: Pos2::new(600.0, 600.0),
                    agent_menu_index: 0,
                };
                this.refresh();
                this.reconcile_startup_thread(&cwd);
                this
            }
            Err(e) => Self {
                apps: HashMap::new(),
                active: String::new(),
                runs: HashMap::new(),
                queued_by: HashMap::new(),
                snapshot: None,
                init_error: Some(e),
                input: String::new(),
                events,
                events_by: HashMap::new(),
                drafts: HashMap::new(),
                last_status: HashMap::new(),
                session_last: HashMap::new(),
                unread: HashSet::new(),
                live_registry: LiveSubagentRegistry::new(),
                status: "Init failed".to_string(),
                icons: IconSet::new(),
                workspace_threads: WorkspaceThreads::new_with_blank("thr_init", default_proj, omo_core::util::now_unix()),
                tabs_path,
                overflow_menu_open: false,
                overflow_menu_anchor: Pos2::new(400.0, 44.0),
                tab_context_open: None,
                adding_project: false,
                focus_project_input: false,
                project_draft: String::new(),
                reply_target: None,
                optimistic_replies: Vec::new(),
                expanded_sessions: HashSet::new(),
                collapsed_subagents: HashSet::new(),
                tree_cache: ThreadTreeCache::new(),
                root_order_seq: 1,
                right_open: true,
                right_tab: RightTab::Moore,
                menu_open: false,
                menu_anchor: Pos2::new(12.0, 40.0),
                session_menu_open: false,
                session_menu_anchor: Pos2::new(600.0, 80.0),
                search_open: false,
                search_query: String::new(),
                search_index: 0,
                show_diagram: false,
                show_help: false,
                focus_composer: false,
                error_state: ErrorBannerState::none(),
                follow: true,
                jump_to_latest: false,
                allow_close: false,
                focus_search: false,
                slash_index: 0,
                slash_dismissed: String::new(),
                composer_rect: Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 90.0)),
                applied_theme: String::new(),
                expanded_tools: HashSet::new(),
                expanded_thinks: HashSet::new(),
                md_cache: MarkdownCache::default(),
                session_meta_cache: HashMap::new(),
                disk_session_cache: HashMap::new(),
                thread_session_index: HashMap::new(),
                toast: None,
                theme_override: None,
                menu_index: 0,
                session_menu_index: 0,
                pending_confirm: None,
                narrow_right_open: false,
                core_expanded: false,
                subagent_expanded: None,
                mailbox_show_outbox: false,
                mailbox_filter_harness: String::new(),
                mailbox_to_harness: "moorefsm".to_string(),
                mailbox_to_actor: String::new(),
                mailbox_topic: String::new(),
                mailbox_body: String::new(),
                mailbox_reply_to: None,
                mailbox_cache: None,
                connect_open: false,
                connect_provider: 0,
                connect_key: String::new(),
                connect_status: None,
                focus_connect_key: false,
                agent_menu_open: false,
                agent_menu_anchor: Pos2::new(600.0, 600.0),
                agent_menu_index: 0,
            },
        }
    }

    fn active_running(&self) -> bool {
        self.runs.contains_key(&self.active)
    }

    pub(crate) fn next_root_order(&mut self) -> u64 {
        self.root_order_seq = self.root_order_seq.wrapping_add(1);
        self.root_order_seq
    }

    fn ensure_session_loaded(&mut self, sid: &str) -> bool {
        if self.apps.contains_key(sid) {
            return true;
        }
        if self.runs.contains_key(sid) {
            return false;
        }
        match App::open(&workspace_arg(), SessionPick::Id(sid)) {
            Ok(app) if app.session.id == sid => {
                self.session_meta_cache.insert(
                    sid.to_string(),
                    (app.session.updated_at, app.session.parent_id.is_some()),
                );
                self.apps.insert(sid.to_string(), app);
                true
            }
            _ => false,
        }
    }

    /// Rebuild the `thread_id -> Vec<session_id>` index from both in-memory apps and persisted
    /// root sessions (`store.list()` + `load_session_thread_meta`), and seed `root_order_seq`
    /// from the highest persisted `omo.desktop.root_order` so new sessions never collide.
    fn rebuild_thread_index(&mut self) {
        if self.apps.is_empty() {
            // All sessions are currently running (apps live in worker threads): keep the
            // last known index instead of clearing it from an empty store handle.
            return;
        }
        let summaries: Vec<SessionSummary> = match self
            .apps
            .get(&self.active)
            .or_else(|| self.apps.values().next())
        {
            Some(app) => app.store.list(),
            None => Vec::new(),
        };
        let mut updates: Vec<(String, u64, Option<CachedDiskSession>)> = Vec::new();
        if let Some(app) = self.apps.get(&self.active).or_else(|| self.apps.values().next()) {
            for s in &summaries {
                let needs_check = match self.disk_session_cache.get(&s.id) {
                    Some((ts, _)) => *ts != s.updated_at,
                    None => true,
                };
                if !needs_check {
                    continue;
                }
                let cached = match app.store.load(&s.id) {
                    Ok(sess) => {
                        if sess.parent_id.is_some() {
                            None
                        } else {
                            let meta = load_session_thread_meta(&sess.meta);
                            Some(CachedDiskSession {
                                thread_id: meta.thread_id,
                                thread_title: meta.thread_title,
                                root_order: meta.root_order,
                                harness: meta.harness,
                                title: sess.title.clone(),
                                messages: sess.messages.len(),
                                blank_only: sess.messages.iter().all(|m| m.role == "system"),
                            })
                        }
                    }
                    Err(_) => None,
                };
                updates.push((s.id.clone(), s.updated_at, cached));
            }
        }
        for (id, ts, cached) in updates {
            self.disk_session_cache.insert(id, (ts, cached));
        }

        let mut groups: HashMap<String, Vec<(u64, String)>> = HashMap::new();
        let mut max_order = 0u64;
        for s in &summaries {
            if let Some((ts, Some(info))) = self.disk_session_cache.get(&s.id) {
                if *ts != s.updated_at {
                    continue;
                }
                if let Some(tid) = info.thread_id.as_ref() {
                    groups
                        .entry(tid.clone())
                        .or_default()
                        .push((info.root_order, s.id.clone()));
                    max_order = max_order.max(info.root_order);
                }
            }
        }
        for (id, a) in &self.apps {
            if a.session.parent_id.is_some() {
                continue;
            }
            let meta = load_session_thread_meta(&a.session.meta);
            if let Some(tid) = meta.thread_id {
                let entry = groups.entry(tid).or_default();
                if !entry.iter().any(|(_, sid)| sid == id) {
                    entry.push((meta.root_order, id.clone()));
                }
                max_order = max_order.max(meta.root_order);
            }
        }
        let mut index: HashMap<String, Vec<String>> = HashMap::new();
        for (tid, mut entries) in groups {
            entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            entries.dedup_by(|a, b| a.1 == b.1);
            index.insert(tid, entries.into_iter().map(|(_, sid)| sid).collect());
        }
        self.thread_session_index = index;
        self.root_order_seq = self.root_order_seq.max(max_order);
    }

    fn thread_sessions(&self, thread_id: &str) -> Vec<String> {
        let mut ids = self
            .thread_session_index
            .get(thread_id)
            .cloned()
            .unwrap_or_default();
        if ids.is_empty()
            && self.runs.contains_key(&self.active)
            && thread_id == self.workspace_threads.active_thread_id
        {
            ids.push(self.active.clone());
        }
        ids
    }

    fn thread_is_running(&self, thread_id: &str) -> bool {
        self.thread_sessions(thread_id)
            .iter()
            .any(|sid| self.runs.contains_key(sid))
    }

    fn thread_is_unread(&self, thread_id: &str) -> bool {
        self.thread_sessions(thread_id)
            .iter()
            .any(|sid| self.unread.contains(sid))
    }

    fn thread_is_blank_only(&self, thread_id: &str) -> bool {
        let sids = self.thread_sessions(thread_id);
        if sids.is_empty() {
            return true;
        }
        if sids.len() > 1 {
            return false;
        }
        let sid = &sids[0];
        if self.runs.contains_key(sid) {
            return false;
        }
        if let Some(a) = self.apps.get(sid) {
            return a.session.messages.iter().all(|m| m.role == "system");
        }
        match self
            .disk_session_cache
            .get(sid)
            .and_then(|(_, cached)| cached.as_ref())
        {
            Some(info) => info.blank_only,
            None => true,
        }
    }

    /// Show the saved active Thread's session on startup rather than whatever `App::new` picked
    /// as the workspace's latest root session (which may belong to a closed Thread).
    fn reconcile_startup_thread(&mut self, _cwd: &std::path::Path) {
        let desired_tid = self.workspace_threads.active_thread_id.clone();
        let desired_sids = self.thread_sessions(&desired_tid);
        if desired_sids.iter().any(|sid| sid == &self.active) {
            return;
        }
        if let Some(sid) = desired_sids.last().cloned() {
            self.expanded_sessions.insert(sid.clone());
            self.switch_session(&sid);
            return;
        }
        let current_tid = self
            .apps
            .get(&self.active)
            .and_then(|a| load_session_thread_meta(&a.session.meta).thread_id);
        if current_tid.as_deref() == Some(desired_tid.as_str()) {
            return;
        }
        if let Ok(mut app) = App::open(&workspace_arg(), SessionPick::Blank) {
            let order = self.next_root_order();
            let ttitle = self
                .workspace_threads
                .get(&desired_tid)
                .map(|t| t.title.clone())
                .unwrap_or_else(|| "New thread".into());
            save_session_thread_meta(&mut app.session.meta, &desired_tid, &ttitle, order, HarnessKind::Moore);
            let sid = app.session.id.clone();
            let _ = app.save();
            self.session_meta_cache.insert(sid.clone(), (app.session.updated_at, false));
            self.apps.insert(sid.clone(), app);
            self.expanded_sessions.insert(sid.clone());
            self.switch_session(&sid);
        }
    }

    /// Ctrl+K session items include both in-memory apps and persisted root sessions on disk.
    fn search_session_items(&mut self) -> Vec<SearchSessionItem> {
        self.rebuild_thread_index();
        let mut items: Vec<SearchSessionItem> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for (id, a) in &self.apps {
            if a.session.parent_id.is_some() {
                continue;
            }
            let meta = load_session_thread_meta(&a.session.meta);
            let tid = meta
                .thread_id
                .unwrap_or_else(|| self.workspace_threads.active_thread_id.clone());
            let ttitle = self
                .workspace_threads
                .get(&tid)
                .map(|t| t.title.clone())
                .or(meta.thread_title)
                .unwrap_or_else(|| "Thread".to_string());
            items.push(SearchSessionItem {
                id: id.clone(),
                thread_id: tid,
                thread_title: ttitle,
                title: a.session.title.clone(),
                harness: meta.harness,
                running: self.runs.contains_key(id),
            });
            seen.insert(id.clone());
        }
        for (id, (_, cached)) in &self.disk_session_cache {
            if seen.contains(id) {
                continue;
            }
            let Some(info) = cached else {
                continue;
            };
            let Some(tid) = info.thread_id.clone() else {
                continue;
            };
            let ttitle = self
                .workspace_threads
                .get(&tid)
                .map(|t| t.title.clone())
                .or_else(|| info.thread_title.clone())
                .unwrap_or_else(|| "Thread".to_string());
            items.push(SearchSessionItem {
                id: id.clone(),
                thread_id: tid,
                thread_title: ttitle,
                title: info.title.clone(),
                harness: info.harness,
                running: self.runs.contains_key(id),
            });
            seen.insert(id.clone());
        }
        items.sort_by(|a, b| {
            a.thread_title
                .cmp(&b.thread_title)
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.id.cmp(&b.id))
        });
        items
    }

    fn new_thread(&mut self, title: Option<&str>) {
        let now = omo_core::util::now_unix();
        let tid = omo_core::util::unique_id("thr");
        let proj = project_chip_label(&workspace_arg().display().to_string());
        self.workspace_threads.open_thread(&tid, title, Some(&proj), now);
        let _ = save_workspace_threads_atomic(&self.tabs_path, &self.workspace_threads);
        if let Ok(mut app) = App::open(&workspace_arg(), SessionPick::Blank) {
            let order = self.next_root_order();
            let ttitle = self.workspace_threads.get(&tid).map(|t| t.title.clone()).unwrap_or_else(|| "New thread".into());
            save_session_thread_meta(&mut app.session.meta, &tid, &ttitle, order, HarnessKind::Moore);
            let sid = app.session.id.clone();
            let _ = app.save();
            self.session_meta_cache.insert(sid.clone(), (app.session.updated_at, false));
            self.apps.insert(sid.clone(), app);
            self.expanded_sessions.insert(sid.clone());
            self.reply_target = None;
            self.switch_session(&sid);
        }
    }

    fn select_thread(&mut self, thread_id: &str) {
        let now = omo_core::util::now_unix();
        if self.workspace_threads.get(thread_id).is_none() {
            return;
        }
        self.workspace_threads.open_thread(thread_id, None, None, now);
        let _ = save_workspace_threads_atomic(&self.tabs_path, &self.workspace_threads);
        self.reply_target = None;
        self.rebuild_thread_index();
        let existing = self.thread_sessions(thread_id);
        if let Some(sid) = existing.last().cloned() {
            self.expanded_sessions.insert(sid.clone());
            self.switch_session(&sid);
        } else if let Ok(mut app) = App::open(&workspace_arg(), SessionPick::Blank) {
            let order = self.next_root_order();
            let ttitle = self.workspace_threads.get(thread_id).map(|t| t.title.clone()).unwrap_or_else(|| "New thread".into());
            save_session_thread_meta(&mut app.session.meta, thread_id, &ttitle, order, HarnessKind::Moore);
            let sid = app.session.id.clone();
            let _ = app.save();
            self.apps.insert(sid.clone(), app);
            self.expanded_sessions.insert(sid.clone());
            self.switch_session(&sid);
        }
    }

    fn close_thread_tab(&mut self, thread_id: &str) {
        let now = omo_core::util::now_unix();
        let blank_only = self.thread_is_blank_only(thread_id);
        let new_tid = omo_core::util::unique_id("thr");
        match self.workspace_threads.close_thread(thread_id, blank_only, &new_tid, now) {
            CloseOutcome::Closed => {
                let _ = save_workspace_threads_atomic(&self.tabs_path, &self.workspace_threads);
                if self.reply_target.as_ref().map(|r| r.thread_id.as_str()) == Some(thread_id) {
                    self.reply_target = None;
                }
                let next_tid = self.workspace_threads.active_thread_id.clone();
                self.select_thread(&next_tid);
            }
            CloseOutcome::ClosedSpawnedBlank { new_thread_id } => {
                let _ = save_workspace_threads_atomic(&self.tabs_path, &self.workspace_threads);
                self.reply_target = None;
                self.select_thread(&new_thread_id);
            }
            CloseOutcome::BlockedPinned => {
                self.push_toast("Unpin this thread before closing it.");
            }
            CloseOutcome::SoleBlankNoop | CloseOutcome::NotFound => {}
        }
    }

    fn switch_session(&mut self, arg: &str) {
        let want = arg.trim();
        if want.is_empty() {
            return;
        }
        let target: Option<String> = if self.apps.contains_key(want) || self.runs.contains_key(want) {
            Some(want.to_string())
        } else {
            let mut ids: Vec<String> = self.snapshot.as_ref().map(|s| s.sessions.iter().map(|x| x.id.clone()).collect()).unwrap_or_default();
            ids.extend(self.apps.keys().cloned());
            ids.extend(self.runs.keys().cloned());
            ids.into_iter().find(|id| id == want || id.starts_with(want))
        };
        let Some(target) = target else {
            self.push_toast(format!("No session matches '{want}'."));
            return;
        };
        if target == self.active {
            return;
        }
        let old = self.active.clone();
        if !self.apps.contains_key(&target) {
            let t0 = std::time::Instant::now();
            match App::open(&workspace_arg(), SessionPick::Id(&target)) {
                Ok(app) if app.session.id == target => {
                    self.session_meta_cache.insert(target.clone(), (app.session.updated_at, app.session.parent_id.is_some()));
                    self.apps.insert(target.clone(), app);
                    omo_core::logging::slow("desktop", "session open", t0.elapsed().as_millis() as u64, 150);
                }
                Ok(_) => {
                    self.push_toast(format!("Session {target} could not be loaded."));
                    return;
                }
                Err(e) => {
                    self.push_toast(format!("Could not open session {target}: {e}"));
                    return;
                }
            }
        }
        if let Some(a) = self.apps.get_mut(&old) {
            let _ = a.save();
        }
        self.drafts.insert(old.clone(), std::mem::take(&mut self.input));
        let old_events = std::mem::take(&mut self.events);
        self.events_by.insert(old.clone(), old_events);
        self.session_last.insert(old.clone(), self.error_state.to_tuple());
        self.error_state.dismiss();
        self.last_status.insert(old.clone(), self.status.clone());
        self.active = target.clone();
        self.input = self.drafts.remove(&target).unwrap_or_default();
        self.events = self.events_by.remove(&target).unwrap_or_default();
        let saved = self.session_last.remove(&target).unwrap_or((None, None));
        self.error_state = ErrorBannerState::from_tuple(saved);
        self.status = self
            .runs
            .get(&target)
            .map(|r| r.status.clone())
            .or_else(|| self.last_status.get(&target).cloned())
            .unwrap_or_else(|| "Ready".to_string());
        self.expanded_tools.clear();
        self.expanded_thinks.clear();
        self.follow = true;
        self.jump_to_latest = false;
        self.unread.remove(&target);
        self.subagent_expanded = None;
        self.focus_composer = true;
        self.refresh();
        omo_core::logging::info("desktop", format!("switched session → {target}"));
    }

    fn tick_triggers_at(&mut self, now_ms: u64) -> bool {
        let mut changed = false;
        for app in self.apps.values_mut() {
            let before: Vec<String> = app
                .session
                .trigger_state
                .open_alerts()
                .into_iter()
                .map(|a| a.id.clone())
                .collect();
            let frozen = app.session.automaton.frozen;
            let _ = app.session.trigger_state.tick(now_ms, frozen);
            let after: Vec<String> = app
                .session
                .trigger_state
                .open_alerts()
                .into_iter()
                .map(|a| a.id.clone())
                .collect();
            if before != after {
                changed = true;
            }
        }
        changed
    }

    fn refresh(&mut self) {
        let t0 = std::time::Instant::now();
        if let Some(app) = self.apps.get(&self.active) {
            let mut new_snap = build_snapshot(app);
            let changed = self.snapshot.as_ref().map(|s| s.session_id != new_snap.session_id).unwrap_or(true);
            let mut map: HashMap<String, SessionSummary> = new_snap.sessions.drain(..).map(|s| (s.id.clone(), s)).collect();
            for (id, a) in &self.apps {
                let s = &a.session;
                self.session_meta_cache.insert(id.clone(), (s.updated_at, s.parent_id.is_some()));
                map.insert(
                    id.clone(),
                    SessionSummary {
                        id: s.id.clone(),
                        title: s.title.clone(),
                        cwd: s.cwd.clone(),
                        updated_at: s.updated_at,
                        messages: s.messages.len(),
                    },
                );
            }
            for (id, r) in &self.runs {
                map.entry(id.clone())
                    .and_modify(|s| {
                        if s.title == "New session" && !r.title.is_empty() {
                            s.title = r.title.clone();
                        }
                    })
                    .or_insert_with(|| SessionSummary {
                        id: id.clone(),
                        title: if r.title.is_empty() { "New session".to_string() } else { r.title.clone() },
                        cwd: String::new(),
                        updated_at: omo_core::util::now_unix(),
                        messages: 1,
                    });
            }
            // Populate parent_id cache lazily for on-disk sessions so child subagent
            // sessions never pollute top-level tabs or the left sidebar.
            for s in map.values() {
                let needs_check = match self.session_meta_cache.get(&s.id) {
                    Some((ts, _)) => *ts != s.updated_at,
                    None => true,
                };
                if needs_check {
                    let is_child = app
                        .store
                        .load(&s.id)
                        .map(|loaded| loaded.parent_id.is_some())
                        .unwrap_or(false);
                    self.session_meta_cache.insert(s.id.clone(), (s.updated_at, is_child));
                }
            }
            let active_id = new_snap.session_id.clone();
            let mut sessions: Vec<SessionSummary> = map
                .into_values()
                .filter(|s| {
                    if s.id == active_id || self.runs.contains_key(&s.id) {
                        return true;
                    }
                    !self.session_meta_cache.get(&s.id).map(|(_, is_child)| *is_child).unwrap_or(false)
                })
                .collect();
            sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            new_snap.sessions = sessions;
            self.snapshot = Some(new_snap);
            if changed {
                self.expanded_tools.clear();
                self.expanded_thinks.clear();
                self.follow = true;
                self.jump_to_latest = false;
                self.subagent_expanded = None;
            }
            omo_core::logging::slow("desktop", "snapshot", t0.elapsed().as_millis() as u64, 60);
        }
        self.rebuild_thread_index();
    }

    fn open_connect_modal(&mut self, provider_idx: usize) {
        self.connect_open = true;
        self.connect_provider = provider_idx.min(omo_core::config::PROVIDERS.len().saturating_sub(1));
        self.connect_key.clear();
        self.connect_status = None;
        self.focus_connect_key = true;
    }

    fn push_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), std::time::Instant::now()));
    }

    fn draw_toast(&mut self, ctx: &egui::Context, p: &Pal) {
        if let Some((msg, at)) = self.toast.clone() {
            if at.elapsed().as_secs_f32() > 3.0 {
                self.toast = None;
                return;
            }
            ctx.request_repaint_after(Duration::from_millis(120));
            let screen = ctx.screen_rect();
            egui::Area::new(egui::Id::new("omo_toast"))
                .order(egui::Order::Tooltip)
                .fixed_pos(Pos2::new(screen.center().x, screen.bottom() - 150.0))
                .pivot(Align2::CENTER_BOTTOM)
                .show(ctx, |ui| {
                    Frame::default()
                        .fill(if p.dark { p.selected } else { p.send_enabled })
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin { left: 12, right: 12, top: 7, bottom: 7 })
                        .shadow(egui::epaint::Shadow { offset: [0, 4], blur: 12, spread: 0, color: p.shadow })
                        .show(ui, |ui| {
                            ui.label(RichText::new(msg).font(prop(13.0)).color(Color32::WHITE));
                        });
                });
        }
    }

    /// Execute a slash command against the resolved target session (global commands ignore the
    /// target and act app-wide, scoped commands mutate/spawn on `session_id`).
    fn exec_slash_for(&mut self, session_id: &str, cmd: &str) {
        let trimmed = cmd.trim();
        let lower = trimmed.to_ascii_lowercase();
        let target_sid = if session_id.trim().is_empty() {
            self.active.clone()
        } else {
            session_id.trim().to_string()
        };
        let is_active = target_sid == self.active;
        if lower == "/new" || lower.starts_with("/new ") {
            let title = trimmed[4..].trim().to_string();
            let target_meta = self.apps.get(&target_sid).map(|a| load_session_thread_meta(&a.session.meta));
            let had_active_before = !self.workspace_threads.active_thread_id.is_empty()
                && self.workspace_threads.get(&self.workspace_threads.active_thread_id).is_some();
            let fallback_tid = omo_core::util::unique_id("thr");
            let active_tid = target_meta
                .as_ref()
                .and_then(|m| m.thread_id.as_deref())
                .filter(|tid| !tid.is_empty() && self.workspace_threads.get(tid).is_some())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    self.workspace_threads
                        .ensure_active_thread(&fallback_tid, omo_core::util::now_unix())
                });
            if !had_active_before {
                let _ = save_workspace_threads_atomic(&self.tabs_path, &self.workspace_threads);
            }
            let thread_title = self
                .workspace_threads
                .get(&active_tid)
                .map(|t| t.title.clone())
                .unwrap_or_else(|| "New thread".to_string());
            let harness = target_meta
                .map(|m| m.harness)
                .unwrap_or(HarnessKind::Moore);
            let next_order = self.next_root_order();
            match App::open(&workspace_arg(), SessionPick::Blank) {
                Ok(mut app) => {
                    if !title.is_empty() {
                        app.session.title = title;
                    }
                    save_session_thread_meta(
                        &mut app.session.meta,
                        &active_tid,
                        &thread_title,
                        next_order,
                        harness,
                    );
                    let id = app.session.id.clone();
                    let _ = app.save();
                    self.session_meta_cache
                        .insert(id.clone(), (app.session.updated_at, false));
                    self.apps.insert(id.clone(), app);
                    self.expanded_sessions.insert(id.clone());
                    if is_active {
                        self.reply_target = None;
                        self.switch_session(&id);
                    } else {
                        self.refresh();
                    }
                    self.events.push(format!("New session {id} started. Other sessions keep running."));
                }
                Err(e) => self.push_toast(format!("Could not create session: {e}")),
            }
            return;
        }
        if lower == "/resume" || lower == "/continue" || lower.starts_with("/resume ") {
            let arg = trimmed.split_once(char::is_whitespace).map(|x| x.1.trim()).unwrap_or("");
            if !arg.is_empty() {
                self.switch_session(arg);
                return;
            }
            let target = self.snapshot.as_ref().and_then(|s| s.sessions.iter().find(|s| s.id != self.active).map(|s| s.id.clone()));
            match target {
                Some(id) => self.switch_session(&id),
                None => self.events.push("No session to resume.".to_string()),
            }
            return;
        }
        if lower == "/compact" || lower.starts_with("/compact ") {
            if self.runs.contains_key(&target_sid) {
                self.push_toast("This session is running — press Esc to stop before compacting it.");
                return;
            }
            if !self.ensure_session_loaded(&target_sid) {
                self.push_toast(format!("Session {target_sid} unavailable."));
                return;
            }
            let keep = trimmed[8..].trim().parse::<usize>().ok();
            self.spawn_job(target_sid, WorkerJob::Compact { keep });
            return;
        }
        if lower == "/connect" || lower == "/login" || lower == "/auth" {
            self.open_connect_modal(0);
            return;
        }
        if lower.starts_with("/connect ") {
            let rest = trimmed[8..].trim();
            let (provider_part, key_part) = if let Some(stripped) = rest.strip_prefix('"') {
                match stripped.split_once('"') {
                    Some((name, after)) => (name.to_string(), after.trim().to_string()),
                    None => (stripped.to_string(), String::new()),
                }
            } else {
                let mut sp = rest.splitn(2, char::is_whitespace);
                (sp.next().unwrap_or("").to_string(), sp.next().unwrap_or("").trim().to_string())
            };
            if let Some(info) = omo_core::config::find_provider(&provider_part) {
                if key_part.is_empty() {
                    let idx = omo_core::config::PROVIDERS.iter().position(|p| p.id == info.id).unwrap_or(0);
                    self.open_connect_modal(idx);
                    return;
                }
            }
        }
        if self.runs.contains_key(&target_sid) {
            let msg = "This session is running; wait for it to finish (other sessions stay usable) or press Esc to stop.".to_string();
            if is_active {
                self.events.push(msg);
            } else {
                self.events_by.entry(target_sid.clone()).or_default().push(msg);
            }
            self.push_toast("This session is running — press Esc to stop.");
            return;
        }
        if !self.ensure_session_loaded(&target_sid) {
            self.push_toast(format!("Session {target_sid} unavailable."));
            return;
        }
        let Some(app) = self.apps.get_mut(&target_sid) else {
            return;
        };
        let outcome = app.handle_slash(cmd);
        {
            let events = if is_active {
                &mut self.events
            } else {
                self.events_by.entry(target_sid.clone()).or_default()
            };
            events.push(format!("> {cmd}"));
            for l in &outcome.lines {
                events.push(l.clone());
            }
            if events.len() > 400 {
                let drain = events.len() - 400;
                events.drain(0..drain);
            }
        }
        let agent_prompt = outcome.agent_prompt;
        let direct_subagent = outcome.direct_subagent;
        let quit = outcome.quit;
        self.refresh();
        if quit {
            self.status = "Closing...".to_string();
        }
        if let Some((agent, prompt)) = direct_subagent {
            self.spawn_job(target_sid, WorkerJob::Subagent { agent, prompt });
        } else if let Some(prompt) = agent_prompt {
            self.spawn_job(target_sid, WorkerJob::Turn { prompt, retry: false });
        }
    }

    /// Target-aware slash entry point for UI actions: global commands stay on the active
    /// session, scoped commands honor the sticky ReplyTarget's session.
    fn exec_slash(&mut self, cmd: &str) {
        let target = slash_target_session(&self.active, self.reply_target.as_ref(), cmd);
        self.exec_slash_for(&target, cmd);
    }

    fn handle_resize(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let screen = ctx.screen_rect();
        let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
            return;
        };
        let m = 6.0;
        let left = pos.x < screen.left() + m;
        let right = pos.x > screen.right() - m;
        let in_captions = pos.x > screen.right() - 142.0 && pos.y < 44.0;
        let top = !in_captions && pos.y < screen.top() + m;
        let bottom = pos.y > screen.bottom() - m;
        let dir = match (left, right, top, bottom) {
            (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
            (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
            (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
            (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
            (true, _, _, _) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
            (_, true, _, _) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
            (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeVertical)),
            (_, _, _, true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
            _ => None,
        };
        if let Some((direction, cursor)) = dir {
            ctx.set_cursor_icon(cursor);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
            }
        }
    }
    fn right_panel_body(
        &mut self,
        ui: &mut egui::Ui,
        p: &Pal,
        running: bool,
        right_w: f32,
        toggle_right: &mut bool,
        actions: &mut Vec<UiAction>,
    ) {
        let p = *p;
        panel_frame(&p).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let Some(snap) = self.snapshot.as_ref() else {
                return;
            };
            ui.add_space(9.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);
                let tab_list = [RightTab::Moore, RightTab::Subagents, RightTab::Mailbox, RightTab::Plugins, RightTab::Inspector];
                let cur_tab = self.right_tab;
                let pill_w = |ui: &egui::Ui, tab: RightTab, labeled: bool| -> f32 {
                    if !labeled {
                        return 8.0 + 15.0 + 8.0;
                    }
                    let font = if cur_tab == tab { med(13.0) } else { prop(13.0) };
                    8.0 + 15.0 + 6.0 + ui.painter().layout_no_wrap(tab.label().to_string(), font, p.text).size().x + 10.0
                };
                let tabs_avail = (ui.available_width() - 36.0).max(0.0);
                let full_w: f32 = tab_list.iter().map(|t| pill_w(ui, *t, true)).sum::<f32>() + 12.0;
                let active_label_w: f32 = tab_list
                    .iter()
                    .map(|t| pill_w(ui, *t, cur_tab == *t))
                    .sum::<f32>()
                    + 12.0;
                let compact = right_w < 360.0 || full_w > tabs_avail;
                let show_active_label = active_label_w <= tabs_avail;
                for tab in tab_list {
                    let is_active = self.right_tab == tab;
                    let label = if compact {
                        if show_active_label && is_active { tab.label() } else { "" }
                    } else {
                        tab.label()
                    };
                    let r = tab_pill(ui, &mut self.icons, &p, tab.icon(), label, is_active);
                    if r.on_hover_text(tab.label()).clicked() {
                        self.right_tab = tab;
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, &mut self.icons, &p, "layout-right", 16.0, p.icon, 28.0).on_hover_text("Close panel").clicked() {
                        *toggle_right = true;
                    }
                });
            });
            ui.add_space(9.0);
            weak_separator(ui, &p);
            ui.add_space(10.0);
            egui::ScrollArea::vertical()
                .id_salt(("right_scroll", self.right_tab.label()))
                .auto_shrink([false, false])
                .show(ui, |ui| match self.right_tab {
                    RightTab::Moore => {
                        card_frame(&p).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("Checks").font(prop(13.0)).color(p.text_weak));
                            ui.add_space(10.0);
                            let (state_dot, state_label, state_output) = if running {
                                (p.accent, "running".to_string(), first_chars(&self.status, 30))
                            } else if snap.moore_frozen || snap.moore_state == "error" {
                                (p.warning, snap.moore_state.clone(), snap.moore_output.clone())
                            } else if snap.moore_state == "idle" || snap.moore_state == "complete" {
                                (p.success, snap.moore_state.clone(), snap.moore_output.clone())
                            } else {
                                (p.accent, snap.moore_state.clone(), snap.moore_output.clone())
                            };
                            ui.horizontal(|ui| {
                                status_dot(ui, state_dot);
                                ui.label(RichText::new(&state_label).font(med(13.0)).color(p.text));
                                ui.label(RichText::new(format!("/ {state_output}")).font(prop(13.0)).color(p.text_weak));
                                if snap.moore_frozen && !running {
                                    ui.label(RichText::new("FROZEN").font(med(11.0)).color(p.warning));
                                }
                            });
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                status_dot(ui, if snap.goal_active { p.success } else if snap.goal_paused { p.warning } else { rgb(0xaeaeae) });
                                let gl = ellipsize(ui.painter(), &snap.goal_line, prop(13.0), p.text_base, (ui.available_width() - 14.0).max(40.0));
                                let (gr, _) = ui.allocate_exact_size(Vec2::new(gl.size().x, 18.0), Sense::hover());
                                ui.painter().galley(Pos2::new(gr.left(), gr.center().y - gl.size().y * 0.5), gl, p.text_base);
                            });
                            ui.add_space(10.0);
                            weak_separator(ui, &p);
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                status_dot(ui, p.info);
                                ui.label(RichText::new(format!("{} · {}", plural(snap.moore_events as usize, "event"), plural(snap.moore_snapshots, "snapshot"))).font(prop(13.0)).color(p.text_base));
                            });
                            if !snap.moore_alerts.is_empty() {
                                ui.add_space(10.0);
                                weak_separator(ui, &p);
                                ui.add_space(10.0);
                                for alert in &snap.moore_alerts {
                                    ui.horizontal_wrapped(|ui| {
                                        status_dot(ui, p.warning);
                                        ui.label(
                                            RichText::new(format!("{} · {}", alert.role, alert.message))
                                                .font(prop(12.5))
                                                .color(p.text_base),
                                        );
                                    });
                                }
                            }
                        });
                        ui.add_space(6.0);
                        let can = !running;
                        let mut moore_action: Option<String> = None;
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                            let wait_tip = "Turn running — press Esc to stop";
                            if custom_button(ui, &p, "Snapshot", true, can).on_hover_text(if can { "Save an automaton snapshot" } else { wait_tip }).clicked() {
                                moore_action = Some("/moore snapshot".into());
                            }
                            if custom_button(ui, &p, if snap.moore_frozen { "Resume" } else { "Freeze" }, false, can).on_hover_text(if can { "Freeze or resume the automaton" } else { wait_tip }).clicked() {
                                moore_action = Some(if snap.moore_frozen { "/moore resume".into() } else { "/moore freeze".into() });
                            }
                            if custom_button(ui, &p, "Rewind", false, can && snap.moore_snapshots > 0).on_hover_text(if snap.moore_snapshots == 0 { "No snapshots yet" } else if can { "Rewind to the last snapshot" } else { wait_tip }).clicked() {
                                moore_action = Some("/moore rewind".into());
                            }
                            if custom_button(ui, &p, "Replay", false, can && !snap.moore_transitions.is_empty()).on_hover_text(if snap.moore_transitions.is_empty() { "No transitions yet" } else if can { "Replay transitions" } else { wait_tip }).clicked() {
                                moore_action = Some("/moore replay".into());
                            }
                            if custom_button(ui, &p, "Diagram", false, true).clicked() {
                                self.show_diagram = true;
                            }
                        });
                        if let Some(cmd) = moore_action {
                            actions.push(UiAction::Slash(cmd));
                        }
                        ui.add_space(4.0);
                        card_frame(&p).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("Recent transitions").font(prop(13.0)).color(p.text_weak));
                            ui.add_space(9.0);
                            if snap.moore_transitions.is_empty() {
                                ui.label(RichText::new("No transitions yet — send a prompt.").font(prop(12.5)).color(p.text_weak));
                            } else {
                                for t in snap.moore_transitions.iter().rev().take(8) {
                                    let (rect, tresp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
                                    let painter = ui.painter().clone();
                                    let g = ellipsize(&painter, t, mono(12.0), p.text_base, rect.width());
                                    painter.galley(Pos2::new(rect.left(), rect.center().y - g.size().y * 0.5), g, p.text_base);
                                    let _ = tresp.on_hover_text(t);
                                }
                            }
                        });
                    }
                    RightTab::Subagents => {
                        let live_opt = self.live_registry.session_map(&self.active);
                        let mut rows: Vec<(String, String, String, String, bool, usize, u64, String, String, bool)> = Vec::new();
                        let known: HashSet<&str> = snap.subagents.iter().map(|r| r.id.as_str()).collect();
                        if let Some(live) = live_opt {
                            for (id, entry) in live.iter() {
                                if !known.contains(id.as_str()) {
                                    rows.push((id.clone(), entry.agent.clone(), "live".to_string(), entry.status.clone(), false, entry.steps, 0, entry.preview.clone(), entry.preview.clone(), true));
                                }
                            }
                        }
                        for r in snap.subagents.iter().rev().take(30) {
                            let (status, steps) = match live_opt.and_then(|m| m.get(&r.id)) {
                                Some(entry) => (entry.status.clone(), entry.steps),
                                None => (r.status.clone(), r.steps),
                            };
                            rows.push((r.id.clone(), r.agent.clone(), r.kind.clone(), status, r.read_only, steps, r.duration_ms, r.prompt.clone(), r.result.clone(), false));
                        }
                        card_frame(&p).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let any_running = rows.iter().any(|r| r.3 == "running");
                                status_dot(ui, if any_running { p.accent } else if rows.is_empty() { p.success } else { p.info });
                                ui.label(RichText::new(format!("{} run{}", rows.len(), if rows.len() == 1 { "" } else { "s" })).font(med(13.0)).color(p.text));
                                ui.label(RichText::new(format!("· {}", snap.model_display)).font(prop(12.0)).color(p.text_weak));
                            });
                            ui.add_space(8.0);
                            if rows.is_empty() {
                                ui.label(RichText::new("No subagent runs yet. Sisyphus delegates with the task tool; run one directly with /subagent <role> <prompt>.").font(prop(12.5)).color(p.text_weak));
                                ui.add_space(6.0);
                                ui.label(RichText::new("Roles: explore · librarian · oracle · hephaestus · metis · momus · prometheus · atlas · sisyphus-junior · multimodal-looker · athena · plan-consultant · plan-reviewer · reviewers · qa-executor").font(mono(11.0)).color(p.text_weaker));
                            } else {
                                for row in rows.iter() {
                                    let (id, agent, kind, status, read_only, steps, duration_ms, prompt, _result, _is_live) = row;
                                    let selected = self.subagent_expanded.as_deref() == Some(id.as_str());
                                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::click());
                                    let painter = ui.painter().clone();
                                    if selected {
                                        painter.rect_filled(rect, CornerRadius::same(8), p.selected);
                                    } else if resp.hovered() {
                                        painter.rect_filled(rect, CornerRadius::same(8), p.card);
                                    }
                                    let phase_offset = (id.bytes().fold(0usize, |acc, b| acc.wrapping_add(b as usize)) % 12) as f32 * 0.25;
                                    paint_mini_automaton_indicator(
                                        ui.ctx(),
                                        &painter,
                                        Pos2::new(rect.left() + 13.0, rect.top() + 16.0),
                                        status.as_str(),
                                        phase_offset,
                                        &p,
                                    );
                                    let ro_reserve = if *read_only { 68.0 } else { 12.0 };
                                    let title_max = (rect.width() - 28.0 - ro_reserve).max(40.0);
                                    let title_fg = if selected { p.text } else { p.text };
                                    let tg = ellipsize(&painter, &format!("{agent} · {kind}"), med(12.5), title_fg, title_max);
                                    painter.galley(Pos2::new(rect.left() + 26.0, rect.top() + 14.0 - tg.size().y * 0.5), tg, title_fg);
                                    let meta = if *duration_ms > 0 {
                                        format!("{status} · {steps} step(s) · {duration_ms}ms")
                                    } else {
                                        format!("{status} · {steps} step(s)")
                                    };
                                    let meta_c = if status == "error" { p.danger } else { p.text_weak };
                                    let mg = ellipsize(&painter, &meta, prop(11.5), meta_c, (rect.width() - 34.0).max(40.0));
                                    painter.galley(Pos2::new(rect.left() + 26.0, rect.top() + 31.0 - mg.size().y * 0.5), mg, meta_c);
                                    if *read_only {
                                        let ro_c = if selected { p.text_weak } else { p.text_weaker };
                                        painter.text(Pos2::new(rect.right() - 8.0, rect.top() + 14.0), Align2::RIGHT_CENTER, "read-only", mono(10.5), ro_c);
                                    }
                                    let safe_tip = redact_sensitive_preview(prompt);
                                    if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(safe_tip).clicked() {
                                        if selected {
                                            self.subagent_expanded = None;
                                        } else {
                                            self.subagent_expanded = Some(id.clone());
                                        }
                                    }
                                }
                            }
                        });
                        if let Some(sel) = self.subagent_expanded.clone() {
                            if let Some(r) = snap.subagents.iter().find(|r| r.id == sel) {
                                ui.add_space(8.0);
                                let safe_prompt = redact_sensitive_preview(&r.prompt);
                                let safe_result = redact_sensitive_preview(if r.result.is_empty() { "(no result yet)" } else { r.result.as_str() });
                                card_frame(&p).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(&r.agent).font(med(13.0)).color(p.text));
                                        ui.label(RichText::new(format!("· {} · {}", r.kind, r.model)).font(mono(10.5)).color(p.text_weak));
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if custom_button(ui, &p, "Copy", false, true).clicked() {
                                                ui.ctx().copy_text(safe_result.clone());
                                            }
                                            if custom_button(ui, &p, "Reply", false, true).clicked() {
                                                let tid = self.workspace_threads.active_thread_id.clone();
                                                let chain = if r.depth >= 2 {
                                                    vec!["Orchestrator".into(), r.agent.clone()]
                                                } else {
                                                    vec![r.agent.clone()]
                                                };
                                                actions.push(UiAction::SetReply(ReplyTarget {
                                                    thread_id: tid,
                                                    session_id: self.active.clone(),
                                                    subagent_id: Some(r.id.clone()),
                                                    depth: r.depth.max(1),
                                                    role_label: r.agent.clone(),
                                                    chain_path: chain,
                                                }));
                                            }
                                        });
                                    });
                                    ui.add_space(6.0);
                                    ui.label(RichText::new("Prompt").font(prop(12.0)).color(p.text_weak));
                                    ui.add(egui::Label::new(RichText::new(&safe_prompt).font(prop(12.5)).color(p.text_base)).selectable(true));
                                    ui.add_space(6.0);
                                    ui.label(RichText::new("Result").font(prop(12.0)).color(p.text_weak));
                                    egui::ScrollArea::vertical().id_salt("subagent_result").max_height(300.0).auto_shrink([false, false]).show(ui, |ui| {
                                        ui.add(egui::Label::new(RichText::new(&safe_result).font(mono(11.5)).color(p.text)).selectable(true));
                                    });
                                });
                            } else if let Some(live) = self.live_registry.get(&self.active, &sel) {
                                ui.add_space(8.0);
                                let safe_preview = redact_sensitive_preview(&live.preview);
                                card_frame(&p).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        status_dot(ui, if live.status == "running" { p.accent } else { p.info });
                                        ui.label(RichText::new(&live.agent).font(med(13.0)).color(p.text));
                                        ui.label(RichText::new(format!("· {} · {} step(s)", live.status, live.steps)).font(mono(10.5)).color(p.text_weak));
                                    });
                                    ui.add_space(6.0);
                                    ui.label(RichText::new("Live preview").font(prop(12.0)).color(p.text_weak));
                                    ui.add(egui::Label::new(RichText::new(if safe_preview.is_empty() { "(starting…)" } else { safe_preview.as_str() }).font(mono(11.5)).color(p.text)).selectable(true));
                                });
                            }
                        }
                    }
                    RightTab::Mailbox => {
                        let store = omo_core::mailbox::MailboxStore::open_default();
                        let filter_key = self.mailbox_filter_harness.trim().to_ascii_lowercase();
                        let cache_stale = self.mailbox_cache.as_ref().map_or(true, |c| {
                            c.filter_key != filter_key || c.fetched_at.elapsed() >= Duration::from_millis(1500)
                        });
                        if cache_stale {
                            let filter = if filter_key.is_empty() {
                                omo_core::mailbox::MailboxFilter::all()
                            } else {
                                omo_core::mailbox::MailboxFilter::for_harness(&filter_key)
                            };
                            self.mailbox_cache = Some(MailboxCache {
                                fetched_at: std::time::Instant::now(),
                                filter_key,
                                inbox: store.list_inbox(&filter),
                                outbox: store.list_outbox(&filter),
                            });
                        }
                        let inbox_items = self
                            .mailbox_cache
                            .as_ref()
                            .map(|c| c.inbox.clone())
                            .unwrap_or_default();
                        let outbox_items = self
                            .mailbox_cache
                            .as_ref()
                            .map(|c| c.outbox.clone())
                            .unwrap_or_default();
                        let unread = inbox_items
                            .iter()
                            .filter(|m| matches!(m.status, omo_core::mailbox::MailboxStatus::Queued | omo_core::mailbox::MailboxStatus::Claimed))
                            .count();

                        card_frame(&p).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let inbox_lbl = if unread > 0 {
                                    format!("Inbox ({unread})")
                                } else {
                                    "Inbox".to_string()
                                };
                                if custom_button(ui, &p, &inbox_lbl, !self.mailbox_show_outbox, true).clicked() {
                                    self.mailbox_show_outbox = false;
                                }
                                let outbox_lbl = format!("Outbox ({})", outbox_items.len());
                                if custom_button(ui, &p, &outbox_lbl, self.mailbox_show_outbox, true).clicked() {
                                    self.mailbox_show_outbox = true;
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if custom_button(ui, &p, "Refresh", false, true).clicked() {
                                        self.mailbox_cache = None;
                                    }
                                });
                            });
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                                for (lbl, val) in [
                                    ("All", ""),
                                    ("turing", "turing"),
                                    ("moorefsm", "moorefsm"),
                                    ("antigravity", "antigravity"),
                                    ("opencode", "opencode"),
                                    ("cli", "cli"),
                                ] {
                                    let active = self.mailbox_filter_harness.eq_ignore_ascii_case(val);
                                    if custom_button(ui, &p, lbl, active, true).clicked() {
                                        self.mailbox_filter_harness = val.to_string();
                                        self.mailbox_cache = None;
                                    }
                                }
                            });
                            ui.add_space(4.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new("Store: ~/.langmatter/mailbox (session & tool agnostic)")
                                        .font(mono(10.0))
                                        .color(p.text_weaker),
                                )
                                .wrap(),
                            );
                        });
                        ui.add_space(8.0);

                        // Inline cross-harness quick composer
                        card_frame(&p).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("Send Message (mailbox_v1)").font(med(12.5)).color(p.text));
                            ui.add_space(4.0);
                            let half_w = ((ui.available_width() - 32.0) * 0.5).max(56.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("To:").font(prop(11.5)).color(p.text_weak));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.mailbox_to_harness)
                                        .hint_text("moorefsm | * | all")
                                        .desired_width(half_w),
                                );
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.mailbox_to_actor)
                                        .hint_text("actor")
                                        .desired_width(ui.available_width().max(48.0)),
                                );
                            });
                            ui.add_space(4.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.mailbox_topic)
                                    .hint_text("Topic")
                                    .desired_width(ui.available_width()),
                            );
                            ui.add_space(4.0);
                            ui.add(
                                egui::TextEdit::multiline(&mut self.mailbox_body)
                                    .hint_text("Message body (redacted before persist)...")
                                    .desired_rows(2)
                                    .desired_width(ui.available_width()),
                            );
                            ui.add_space(6.0);
                            let can_send = !self.mailbox_body.trim().is_empty();
                            ui.horizontal(|ui| {
                                if let Some(rt) = self.mailbox_reply_to.clone() {
                                    ui.label(RichText::new(format!("reply: {}", first_chars(&rt, 14))).font(mono(10.0)).color(p.accent));
                                    if custom_button(ui, &p, "×", false, true).clicked() {
                                        self.mailbox_reply_to = None;
                                    }
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if custom_button(ui, &p, "Send", true, can_send).clicked() {
                                        let to_h = self.mailbox_to_harness.trim();
                                        let to_a = self.mailbox_to_actor.trim();
                                        let topic = if self.mailbox_topic.trim().is_empty() {
                                            "Message".to_string()
                                        } else {
                                            self.mailbox_topic.trim().to_string()
                                        };
                                        let mut env = omo_core::mailbox::MailboxEnvelope::new(
                                            omo_core::mailbox::MailboxParty {
                                                harness: "turing".to_string(),
                                                actor: snap.active_agent_name.clone(),
                                                session_id: Some(snap.session_id.clone()),
                                                workspace: self
                                                    .apps
                                                    .get(&snap.session_id)
                                                    .and_then(|a| a.cwd.file_name())
                                                    .and_then(|n| n.to_str())
                                                    .map(str::to_string),
                                            },
                                            omo_core::mailbox::MailboxTarget {
                                                harness: if to_h.is_empty() || to_h == "*" || to_h.eq_ignore_ascii_case("all") {
                                                    None
                                                } else {
                                                    Some(to_h.to_string())
                                                },
                                                actor: if to_a.is_empty() || to_a == "*" { None } else { Some(to_a.to_string()) },
                                                channel: None,
                                                session_id: None,
                                            },
                                            if self.mailbox_reply_to.is_some() {
                                                omo_core::mailbox::MailboxKind::Reply
                                            } else {
                                                omo_core::mailbox::MailboxKind::Task
                                            },
                                            topic,
                                            self.mailbox_body.trim().to_string(),
                                        );
                                        env.reply_to = self.mailbox_reply_to.clone();
                                        match store.send(env) {
                                            Ok(saved) => {
                                                self.mailbox_topic.clear();
                                                self.mailbox_body.clear();
                                                self.mailbox_reply_to = None;
                                                self.mailbox_cache = None;
                                                self.toast = Some((
                                                    format!("Sent {} to {}", saved.id, saved.to.harness.as_deref().unwrap_or("*")),
                                                    std::time::Instant::now(),
                                                ));
                                            }
                                            Err(e) => {
                                                self.toast = Some((format!("Mailbox error: {e}"), std::time::Instant::now()));
                                            }
                                        }
                                    }
                                });
                            });
                        });
                        ui.add_space(8.0);

                        let list = if self.mailbox_show_outbox { &outbox_items } else { &inbox_items };
                        if list.is_empty() {
                            card_frame(&p).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(if self.mailbox_show_outbox {
                                            "Outbox is empty. Send a message above or via /mail."
                                        } else {
                                            "Inbox is empty. Any harness, CLI, or MooreFSM can drop mailbox_v1 envelopes here."
                                        })
                                        .font(prop(12.0))
                                        .color(p.text_weak),
                                    )
                                    .wrap(),
                                );
                            });
                        } else {
                            for m in list.iter().take(30) {
                                card_frame(&p).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    let safe_from_h = omo_core::util::redact_secrets(&m.from.harness);
                                    let safe_from_a = omo_core::util::redact_secrets(&m.from.actor);
                                    let safe_to = omo_core::util::redact_secrets(m.to.harness.as_deref().unwrap_or("*"));
                                    let safe_topic = omo_core::util::redact_secrets(&m.topic);
                                    let safe_body = redact_sensitive_preview(&omo_core::util::redact_secrets(&m.body));
                                    ui.horizontal(|ui| {
                                        let hdr = first_chars(&format!("{safe_from_h} · {safe_from_a} → {safe_to}"), 34);
                                        ui.label(RichText::new(hdr).font(mono(10.5)).color(p.accent));
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.label(RichText::new(m.status.as_str()).font(mono(10.0)).color(p.text_weak));
                                        });
                                    });
                                    if !safe_topic.is_empty() {
                                        ui.add(egui::Label::new(RichText::new(safe_topic).font(med(12.5)).color(p.text)).wrap());
                                    }
                                    ui.add_space(2.0);
                                    ui.add(
                                        egui::Label::new(RichText::new(safe_body).font(prop(12.0)).color(p.text_base))
                                            .wrap()
                                            .selectable(true),
                                    );
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(first_chars(&m.id, 22)).font(mono(10.0)).color(p.text_weaker));
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if !self.mailbox_show_outbox {
                                                if custom_button(ui, &p, "Ack", false, true).clicked() {
                                                    self.mailbox_cache = None;
                                                    match store.ack(&m.id) {
                                                        Ok(_) => {
                                                            self.toast = Some((format!("Acknowledged {}", m.id), std::time::Instant::now()));
                                                        }
                                                        Err(e) => {
                                                            self.toast = Some((format!("Ack failed: {e}"), std::time::Instant::now()));
                                                        }
                                                    }
                                                }
                                                if m.status == omo_core::mailbox::MailboxStatus::Queued
                                                    && custom_button(ui, &p, "Claim", false, true).clicked()
                                                {
                                                    self.mailbox_cache = None;
                                                    match store.claim(&m.id) {
                                                        Ok(_) => {
                                                            self.toast = Some((format!("Claimed {}", m.id), std::time::Instant::now()));
                                                        }
                                                        Err(e) => {
                                                            self.toast = Some((format!("Claim failed: {e}"), std::time::Instant::now()));
                                                        }
                                                    }
                                                }
                                            }
                                            if custom_button(ui, &p, "Reply", false, true).clicked() {
                                                self.mailbox_to_harness = safe_from_h;
                                                self.mailbox_to_actor = safe_from_a;
                                                self.mailbox_topic = format!("Re: {}", omo_core::util::redact_secrets(&m.topic));
                                                self.mailbox_reply_to = Some(m.id.clone());
                                            }
                                        });
                                    });
                                });
                                ui.add_space(6.0);
                            }
                        }
                    }
                    RightTab::Plugins => {
                        let enabled = snap.plugins.iter().filter(|x| x.enabled).count();
                        let total = snap.plugins.len();
                        ui.label(RichText::new(format!("{enabled} enabled of {total} specs · {} tools", snap.enabled_tools)).font(prop(12.5)).color(p.text_weak));
                        ui.add_space(4.0);
                        if custom_button(ui, &p, if self.core_expanded { "Hide core capabilities" } else { "Show core capabilities (6)" }, false, true).clicked() {
                            self.core_expanded = !self.core_expanded;
                        }
                        if self.core_expanded {
                            card_frame(&p).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                for pl in snap.plugins.iter().filter(|x| x.kind == PluginKind::Core) {
                                    ui.label(RichText::new(format!("{} — {}", pl.name, pl.description)).font(prop(12.0)).color(p.text_base));
                                    ui.add_space(2.0);
                                }
                            });
                            ui.add_space(6.0);
                        }
                        let mut toggle: Option<(String, bool)> = None;
                        for pl in snap.plugins.iter().filter(|x| x.kind == PluginKind::Plugin) {
                            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(rect, CornerRadius::same(8), p.card);
                            }
                            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)));
                            child.add_space(4.0);
                            let mut enabled = pl.enabled;
                            let cb = checkbox_enabled(&mut child, &p, enabled, !running);
                            if (cb.clicked() || resp.clicked()) && !running {
                                enabled = !enabled;
                                toggle = Some((pl.id.clone(), enabled));
                            }
                            child.add_space(2.0);
                            child.label(RichText::new(&pl.name).font(prop(13.5)).color(p.text));
                            child.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_space(6.0);
                                ui.label(RichText::new(&pl.category).font(prop(11.0)).color(p.text_weak));
                            });
                            resp.on_hover_text(&pl.description);
                        }
                        if let Some((id, enabled)) = toggle {
                            actions.push(UiAction::Slash(format!(
                                "/plugin {} {}",
                                if enabled { "enable" } else { "disable" },
                                id
                            )));
                        }
                    }
                    RightTab::Inspector => {
                        card_frame(&p).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("Model").font(prop(13.0)).color(p.text_base));
                            ui.add_space(4.0);
                            ui.label(RichText::new(&snap.model_display).font(prop(15.0)).color(p.text));
                            ui.label(RichText::new(&snap.model_id).font(mono(11.0)).color(p.text_weak));
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                status_dot(ui, p.success);
                                ui.label(RichText::new("Only model available post-install").font(prop(12.5)).color(p.success));
                            });
                            ui.horizontal(|ui| {
                                status_dot(ui, p.accent);
                                ui.label(RichText::new(format!("reasoning: {}", snap.reasoning)).font(prop(12.5)).color(p.text_base));
                            });
                        });
                        ui.add_space(6.0);
                        card_frame(&p).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("Session").font(prop(13.0)).color(p.text_base));
                            ui.add_space(4.0);
                            for line in &snap.status_lines {
                                ui.label(RichText::new(redact_sensitive_preview(line)).font(prop(12.0)).color(p.text_base));
                            }
                            ui.add_space(4.0);
                            ui.label(RichText::new(format!("Last usage: {}", snap.last_usage)).font(mono(11.0)).color(p.text_weak));
                            ui.label(RichText::new(format!("Telemetry: {}", snap.telemetry_summary)).font(mono(11.0)).color(p.text_weak));
                            ui.label(RichText::new(format!("Hooks: {}", snap.hook_summary)).font(mono(11.0)).color(p.text_weak));
                            ui.label(RichText::new(format!("Credential: {}", redact_sensitive_preview(&snap.credential_label))).font(mono(11.0)).color(p.text_weak));
                            ui.label(RichText::new(format!("Context: ~{} tokens · {}", snap.tokens_est, snap.compaction_line)).font(mono(11.0)).color(p.text_weak));
                            ui.label(RichText::new(&snap.loop_line).font(mono(11.0)).color(p.text_weak));
                            ui.label(RichText::new(format!("Effort policy: {} · last: {}", snap.effort_policy, snap.last_effort)).font(mono(11.0)).color(p.text_weak));
                        });
                        ui.add_space(6.0);
                        card_frame(&p).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("Lifecycle Hooks").font(prop(13.0)).color(p.text_base));
                            ui.add_space(4.0);
                            if snap.recent_hooks.is_empty() {
                                ui.label(RichText::new("No hook executions yet.").font(prop(12.0)).color(p.text_weak));
                            } else {
                                for rec in snap.recent_hooks.iter().rev() {
                                    let color = if rec.blocked {
                                        p.danger
                                    } else if rec.outcome == omo_core::hooks::HookOutcome::Allowed {
                                        p.success
                                    } else {
                                        p.warning
                                    };
                                    let tool = rec.tool_name.as_deref().unwrap_or("-");
                                    let line = format!(
                                        "{} [{}] {} ({tool}) {}ms",
                                        rec.event.as_str(),
                                        rec.outcome.as_str(),
                                        rec.rule_name,
                                        rec.duration_ms
                                    );
                                    ui.label(RichText::new(redact_sensitive_preview(&line)).font(mono(11.0)).color(color));
                                }
                            }
                        });
                        ui.add_space(6.0);
                        egui::CollapsingHeader::new(RichText::new("Environment Readiness").font(prop(13.0)).color(p.text_base))
                            .default_open(false)
                            .show(ui, |ui| {
                                for entry in &snap.env_status {
                                    let color = if entry.set { p.success } else { p.text_weak };
                                    ui.label(
                                        RichText::new(format!(
                                            "{}: {}",
                                            entry.name,
                                            if entry.set { "set" } else { "unset" }
                                        ))
                                        .font(mono(11.0))
                                        .color(color),
                                    );
                                }
                            });
                        ui.add_space(6.0);
                        card_frame(&p).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("Activity").font(prop(13.0)).color(p.text_base));
                            ui.add_space(4.0);
                            if self.events.is_empty() {
                                ui.label(RichText::new("(empty)").font(prop(12.0)).color(p.text_weak));
                            } else {
                                for line in self.events.iter().rev().take(24).collect::<Vec<_>>().into_iter().rev() {
                                    ui.label(RichText::new(redact_sensitive_preview(&first_chars(line, 150))).font(mono(11.0)).color(p.text_base));
                                }
                            }
                        });
                        ui.add_space(6.0);
                        egui::CollapsingHeader::new(RichText::new("Doctor").font(prop(13.0)).color(p.text_base))
                            .default_open(false)
                            .show(ui, |ui| {
                                for line in &snap.doctor_lines {
                                    let color = if line.starts_with("PASS") {
                                        p.success
                                    } else if line.starts_with("WARN") {
                                        p.warning
                                    } else {
                                        p.text_base
                                    };
                                    ui.label(RichText::new(redact_sensitive_preview(line)).font(mono(11.0)).color(color));
                                }
                            });
                    }
                });
        });
    }
}

fn draw_app_menu(
    ctx: &egui::Context,
    app: &mut OmoDesktopApp,
    p: &Pal,
    actions: &mut Vec<UiAction>,
) {
    let screen = ctx.screen_rect();
    let narrow = !ViewportClass::from_width(screen.width()).docks_right_panel();
    let right_shown = if narrow { app.narrow_right_open } else { app.right_open };
    let theme_now = app.snapshot.as_ref().map(|s| s.theme.clone()).unwrap_or_default();
    let cmd_hint = slash::COMMANDS.len().to_string();
    let light_hint = if theme_now == "light" { "✓" } else { "" };
    let dark_hint = if theme_now == "dark" { "✓" } else { "" };
    let entries: Vec<(&str, &str, &str, UiAction)> = vec![
        ("new-session", "New thread", "Ctrl+N", UiAction::NewThread),
        ("magnifying-glass", "Search threads", "Ctrl+K", UiAction::OpenSearch),
        ("layout-right", if right_shown { "Hide right panel" } else { "Show right panel" }, "", UiAction::ToggleRight),
        ("appearance", "Light theme", light_hint, UiAction::Theme("light")),
        ("appearance", "Dark theme", dark_hint, UiAction::Theme("dark")),
        ("archive", "Write handoff", "", UiAction::Slash("/handoff".into())),
        ("circle-exclamation", "Bug report", "", UiAction::Slash("/bug".into())),
        ("shield-lock", "Doctor", "", UiAction::Slash("/doctor".into())),
        ("prompt", "Commands", &cmd_hint, UiAction::ShowHelp(true)),
        ("close", "Quit", "", UiAction::ConfirmQuit),
    ];
    let n = entries.len();
    if app.menu_index >= n {
        app.menu_index = 0;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
        app.menu_index = (app.menu_index + 1) % n;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
        app.menu_index = (app.menu_index + n - 1) % n;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
        if let Some(e) = entries.get(app.menu_index) {
            actions.push(e.3.clone());
        }
        app.menu_open = false;
        app.menu_index = 0;
        return;
    }
    let mut close = false;
    let selected_idx = app.menu_index;
    let mut new_index: Option<usize> = None;
    egui::Area::new(egui::Id::new("menu_backdrop"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::ZERO)
        .show(ctx, |ui| {
            let (_, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            if resp.clicked() || resp.secondary_clicked() {
                close = true;
            }
        });
    let est_h = (entries.len() as f32 * 32.0 + 28.0).min(screen.height() - 16.0);
    let (ax, ay) = clamp_popover((app.menu_anchor.x, app.menu_anchor.y), (250.0, est_h), (screen.width(), screen.height()), 8.0);
    let anchor = Pos2::new(ax, ay);
    egui::Area::new(egui::Id::new("app_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            Frame::default()
                .fill(p.panel)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(6))
                .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: p.shadow })
                .show(ui, |ui| {
                    ui.set_width(238.0);
                    let mut item = |ui: &mut egui::Ui, icons: &mut IconSet, idx: usize, icon: &str, label: &str, hint: &str, act: &UiAction| {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
                        let painter = ui.painter().clone();
                        let selected = idx == selected_idx;
                        if selected || resp.hovered() {
                            painter.rect_filled(rect, CornerRadius::same(6), p.panel_hover);
                        }
                        if resp.has_focus() {
                            focus_ring(&painter, rect, 6.0, p);
                        }
                        if resp.hovered() {
                            new_index = Some(idx);
                        }
                        let ir = Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.center().y - 8.0), Vec2::splat(16.0));
                        icons.paint(ui.ctx(), &painter, icon, ir, p.icon);
                        painter.text(Pos2::new(rect.left() + 32.0, rect.center().y), Align2::LEFT_CENTER, label, prop(13.5), p.text);
                        if !hint.is_empty() {
                            painter.text(Pos2::new(rect.right() - 8.0, rect.center().y), Align2::RIGHT_CENTER, hint, prop(11.5), p.text_weak);
                        }
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            actions.push(act.clone());
                            close = true;
                        }
                    };
                    for (idx, e) in entries.iter().enumerate() {
                        if idx == 3 || idx == 5 || idx == 9 {
                            weak_separator(ui, p);
                        }
                        item(ui, &mut app.icons, idx, e.0, e.1, e.2, &e.3);
                    }
                });
        });
    if let Some(i) = new_index {
        app.menu_index = i;
    }
    if close {
        app.menu_open = false;
        app.menu_index = 0;
    }
}

fn draw_session_menu(
    ctx: &egui::Context,
    app: &mut OmoDesktopApp,
    p: &Pal,
    actions: &mut Vec<UiAction>,
) {
    let screen = ctx.screen_rect();
    let entries: Vec<(&str, &str, UiAction)> = vec![
        ("archive", "Write handoff", UiAction::Slash("/handoff".into())),
        ("file-document", "Export transcript", UiAction::Slash("/export".into())),
        ("collapse", "Compact transcript", UiAction::Slash("/compact".into())),
        ("arrow-left", "Undo", UiAction::Slash("/undo".into())),
        ("arrow-right", "Redo", UiAction::Slash("/redo".into())),
        ("circle-x", "Clear transcript", UiAction::ConfirmClear),
        ("circle-exclamation", "Bug report", UiAction::Slash("/bug".into())),
        ("new-session", "New session", UiAction::Slash("/new".into())),
    ];
    let n = entries.len();
    if app.session_menu_index >= n {
        app.session_menu_index = 0;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
        app.session_menu_index = (app.session_menu_index + 1) % n;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
        app.session_menu_index = (app.session_menu_index + n - 1) % n;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
        if let Some(e) = entries.get(app.session_menu_index) {
            actions.push(e.2.clone());
        }
        app.session_menu_open = false;
        app.session_menu_index = 0;
        return;
    }
    let mut close = false;
    let selected_idx = app.session_menu_index;
    let mut new_index: Option<usize> = None;
    egui::Area::new(egui::Id::new("session_menu_backdrop"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::ZERO)
        .show(ctx, |ui| {
            let (_, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            if resp.clicked() || resp.secondary_clicked() {
                close = true;
            }
        });
    let est_h = (entries.len() as f32 * 32.0 + 24.0).min(screen.height() - 16.0);
    let (ax, ay) = clamp_popover((app.session_menu_anchor.x, app.session_menu_anchor.y), (232.0, est_h), (screen.width(), screen.height()), 8.0);
    let anchor = Pos2::new(ax, ay);
    egui::Area::new(egui::Id::new("session_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            Frame::default()
                .fill(p.panel)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(6))
                .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: p.shadow })
                .show(ui, |ui| {
                    ui.set_width(220.0);
                    let mut item = |ui: &mut egui::Ui, icons: &mut IconSet, idx: usize, icon: &str, label: &str, act: &UiAction| {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
                        let painter = ui.painter().clone();
                        let selected = idx == selected_idx;
                        if selected || resp.hovered() {
                            painter.rect_filled(rect, CornerRadius::same(6), p.panel_hover);
                        }
                        if resp.has_focus() {
                            focus_ring(&painter, rect, 6.0, p);
                        }
                        if resp.hovered() {
                            new_index = Some(idx);
                        }
                        let ir = Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.center().y - 8.0), Vec2::splat(16.0));
                        icons.paint(ui.ctx(), &painter, icon, ir, p.icon);
                        painter.text(Pos2::new(rect.left() + 32.0, rect.center().y), Align2::LEFT_CENTER, label, prop(13.5), p.text);
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            actions.push(act.clone());
                            close = true;
                        }
                    };
                    for (idx, e) in entries.iter().enumerate() {
                        if idx == 6 {
                            weak_separator(ui, p);
                        }
                        item(ui, &mut app.icons, idx, e.0, e.1, &e.2);
                    }
                });
        });
    if let Some(i) = new_index {
        app.session_menu_index = i;
    }
    if close {
        app.session_menu_open = false;
        app.session_menu_index = 0;
    }
}

fn draw_thread_overflow_menu(
    ctx: &egui::Context,
    app: &mut OmoDesktopApp,
    p: &Pal,
    actions: &mut Vec<UiAction>,
) {
    let screen = ctx.screen_rect();
    let mut close = false;
    egui::Area::new(egui::Id::new("overflow_backdrop"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::ZERO)
        .show(ctx, |ui| {
            let (_, r) = ui.allocate_exact_size(screen.size(), Sense::click());
            if r.clicked() || r.secondary_clicked() {
                close = true;
            }
        });
    let items: Vec<(String, String, bool, bool, bool)> = app
        .workspace_threads
        .open_threads()
        .into_iter()
        .map(|t| {
            (
                t.id.clone(),
                t.title.clone(),
                t.id == app.workspace_threads.active_thread_id,
                t.pinned,
                app.thread_is_running(&t.id),
            )
        })
        .collect();
    let (ax, ay) = clamp_popover(
        (app.overflow_menu_anchor.x, app.overflow_menu_anchor.y),
        (260.0, (items.len() as f32 * 30.0 + 18.0).min(360.0)),
        (screen.width(), screen.height()),
        8.0,
    );
    egui::Area::new(egui::Id::new("overflow_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::new(ax, ay))
        .show(ctx, |ui| {
            Frame::default()
                .fill(p.panel)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(6))
                .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: p.shadow })
                .show(ui, |ui| {
                    ui.set_width(248.0);
                    egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                        for (id, title, active, pinned, is_running) in items {
                            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
                            let painter = ui.painter().clone();
                            if active {
                                painter.rect_filled(rect, CornerRadius::same(6), p.selected);
                            } else if resp.hovered() {
                                painter.rect_filled(rect, CornerRadius::same(6), p.panel_hover);
                            }
                            let slot = Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.center().y - 7.0), Vec2::splat(14.0));
                            if is_running {
                                paint_spinner(&painter, slot.center(), 4.5, ui.input(|i| i.time) as f32, p.accent);
                            } else if pinned {
                                app.icons.paint(ui.ctx(), &painter, "pin", Rect::from_center_size(slot.center(), Vec2::splat(12.0)), p.text_weak);
                            } else {
                                painter.circle_filled(slot.center(), 2.25, p.text_weaker);
                            }
                            let g = ellipsize(&painter, &title, if active { med(13.0) } else { prop(13.0) }, p.text, rect.width() - 36.0);
                            painter.galley(Pos2::new(slot.right() + 6.0, rect.center().y - g.size().y * 0.5), g, p.text);
                            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                actions.push(UiAction::SelectThread(id));
                                close = true;
                            }
                        }
                    });
                });
        });
    if close {
        app.overflow_menu_open = false;
    }
}

fn draw_tab_context_menu(
    ctx: &egui::Context,
    app: &mut OmoDesktopApp,
    p: &Pal,
    actions: &mut Vec<UiAction>,
) {
    let Some((tid, anchor)) = app.tab_context_open.clone() else {
        return;
    };
    let screen = ctx.screen_rect();
    let pinned = app.workspace_threads.get(&tid).map(|t| t.pinned).unwrap_or(false);
    let mut close = false;
    egui::Area::new(egui::Id::new("tab_ctx_backdrop"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::ZERO)
        .show(ctx, |ui| {
            let (_, r) = ui.allocate_exact_size(screen.size(), Sense::click());
            if r.clicked() || r.secondary_clicked() {
                close = true;
            }
        });
    let (ax, ay) = clamp_popover((anchor.x, anchor.y), (190.0, 114.0), (screen.width(), screen.height()), 8.0);
    egui::Area::new(egui::Id::new("tab_ctx_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::new(ax, ay))
        .show(ctx, |ui| {
            Frame::default()
                .fill(p.panel)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(6))
                .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: p.shadow })
                .show(ui, |ui| {
                    ui.set_width(178.0);
                    let entries = [
                        ("pin", if pinned { "Unpin thread" } else { "Pin thread" }, UiAction::TogglePinThread(tid.clone())),
                        ("plus", "New thread", UiAction::NewThread),
                        ("close", "Close thread", UiAction::CloseThread(tid.clone())),
                    ];
                    for (icon, label, act) in entries {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
                        let painter = ui.painter().clone();
                        if resp.hovered() {
                            painter.rect_filled(rect, CornerRadius::same(6), p.panel_hover);
                        }
                        let ir = Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.center().y - 7.0), Vec2::splat(14.0));
                        app.icons.paint(ui.ctx(), &painter, icon, ir, p.icon);
                        painter.text(Pos2::new(ir.right() + 8.0, rect.center().y), Align2::LEFT_CENTER, label, prop(13.0), p.text);
                        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            actions.push(act);
                            close = true;
                        }
                    }
                });
        });
    if close {
        app.tab_context_open = None;
    }
}

fn draw_search_modal(
    ctx: &egui::Context,
    app: &mut OmoDesktopApp,
    p: &Pal,
    actions: &mut Vec<UiAction>,
) {
    let screen = ctx.screen_rect();
    let (mx, my, mw, mh) = modal_bounds((screen.width(), screen.height()), 540.0, 420.0, 16.0);
    let mut close = false;
    egui::Area::new(egui::Id::new("search_backdrop"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::ZERO)
        .show(ctx, |ui| {
            let (rect, r) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(rect, CornerRadius::same(0), modal_scrim(p));
            if r.clicked() || r.secondary_clicked() {
                close = true;
            }
        });
    let session_items: Vec<SearchSessionItem> = app.search_session_items();
    let mut subagent_items: Vec<SearchSubagentItem> = Vec::new();
    for (sid, a) in &app.apps {
        let meta = load_session_thread_meta(&a.session.meta);
        let tid = meta.thread_id.unwrap_or_else(|| app.workspace_threads.active_thread_id.clone());
        let ttitle = app.workspace_threads.get(&tid).map(|t| t.title.clone()).unwrap_or_else(|| "Thread".into());
        let inputs: Vec<SubagentInput> = a
            .subagents
            .iter()
            .map(|r| SubagentInput {
                id: r.id.clone(),
                session_id: r.session_id.clone(),
                parent_id: r.parent_id.clone(),
                agent: r.agent.clone(),
                kind: r.kind.clone(),
                status: r.status.clone(),
                steps: r.steps,
                duration_ms: r.duration_ms,
                read_only: r.read_only,
                depth: r.depth,
                prompt: r.prompt.clone(),
                result: r.result.clone(),
            })
            .collect();
        let tree = build_subagent_tree(&inputs);
        for (node, chain_path) in flatten_subagent_tree_with_chains(&tree, "Orchestrator") {
            subagent_items.push(SearchSubagentItem {
                id: node.id.clone(),
                session_id: sid.clone(),
                thread_id: tid.clone(),
                thread_title: ttitle.clone(),
                agent: node.agent.clone(),
                status: node.status.clone(),
                depth: node.depth.max(1),
                chain_path,
            });
        }
    }
    let hits = search_workspace(&app.search_query, &app.workspace_threads.threads, &session_items, &subagent_items);
    if !hits.is_empty() && app.search_index >= hits.len() {
        app.search_index = 0;
    }
    let mut activate: Option<usize> = None;
    if !hits.is_empty() {
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
            app.search_index = (app.search_index + 1) % hits.len();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
            app.search_index = (app.search_index + hits.len() - 1) % hits.len();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
            activate = Some(app.search_index);
        }
    }
    let sel_idx = app.search_index;
    egui::Area::new(egui::Id::new("search_modal"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::new(mx, my))
        .show(ctx, |ui| {
            Frame::default()
                .fill(p.panel)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(12))
                .shadow(egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: p.shadow })
                .show(ui, |ui| {
                    ui.set_width((mw - 24.0).max(200.0));
                    ui.horizontal(|ui| {
                        let (ir, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                        let painter = ui.painter().clone();
                        app.icons.paint(ui.ctx(), &painter, "magnifying-glass", ir, p.text_weak);
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut app.search_query)
                                .id(egui::Id::new("thread_search_input"))
                                .frame(false)
                                .font(prop(14.0))
                                .text_color(p.text)
                                .hint_text(RichText::new("Search threads, orchestrators, subagents…").color(p.text_weak))
                                .desired_width(f32::INFINITY),
                        );
                        if app.focus_search {
                            r.request_focus();
                            app.focus_search = false;
                        }
                        if !app.search_query.is_empty() && icon_button(ui, &mut app.icons, p, "close", 12.0, p.icon, 24.0).clicked() {
                            app.search_query.clear();
                        }
                    });
                    ui.add_space(8.0);
                    weak_separator(ui, p);
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical().id_salt("search_hits").max_height((mh - 92.0).max(120.0)).show(ui, |ui| {
                        if hits.is_empty() {
                            ui.add_space(12.0);
                            ui.label(RichText::new("No matching threads, sessions, or subagents.").font(prop(13.0)).color(p.text_weak));
                        } else {
                            for (idx, hit) in hits.iter().enumerate() {
                                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
                                let painter = ui.painter().clone();
                                if idx == sel_idx || resp.hovered() {
                                    painter.rect_filled(rect, CornerRadius::same(7), p.card);
                                }
                                if resp.hovered() {
                                    app.search_index = idx;
                                }
                                match hit {
                                    SearchHit::Thread { title, subtitle, open, .. } => {
                                        let ir = Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.center().y - 7.0), Vec2::splat(14.0));
                                        app.icons.paint(ui.ctx(), &painter, "branch", ir, if *open { p.text_base } else { p.text_weak });
                                        let tg = ellipsize(&painter, title, med(13.0), p.text, rect.width() - 120.0);
                                        painter.galley(Pos2::new(ir.right() + 8.0, rect.top() + 6.0), tg, p.text);
                                        let sg = ellipsize(&painter, subtitle, mono(10.5), p.text_weak, rect.width() - 48.0);
                                        painter.galley(Pos2::new(ir.right() + 8.0, rect.top() + 22.0), sg, p.text_weak);
                                    }
                                    SearchHit::Session { title, in_thread, harness, running, .. } => {
                                        let ir = Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.center().y - 7.0), Vec2::splat(14.0));
                                        app.icons.paint(ui.ctx(), &painter, harness.icon_name(), ir, if *running { p.accent } else { p.text_base });
                                        let badge = format!("in {in_thread}");
                                        let bg = painter.layout_no_wrap(badge, mono(10.5), p.text_weak);
                                        let max_t = (rect.width() - 48.0 - bg.size().x).max(40.0);
                                        let tg = ellipsize(&painter, title, prop(13.0), p.text, max_t);
                                        painter.galley(Pos2::new(ir.right() + 8.0, rect.center().y - tg.size().y * 0.5), tg, p.text);
                                        painter.galley(Pos2::new(rect.right() - 8.0 - bg.size().x, rect.center().y - bg.size().y * 0.5), bg, p.text_weak);
                                    }
                                    SearchHit::Subagent { agent, in_thread, status, depth, chain_path, .. } => {
                                        let ir = Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.center().y - 7.0), Vec2::splat(14.0));
                                        app.icons.paint(ui.ctx(), &painter, "prompt", ir, p.text_weak);
                                        let label = if *depth >= 2 && !chain_path.is_empty() {
                                            format!("{} · {status}", chain_path.join(" › "))
                                        } else {
                                            format!("{agent} · {status}")
                                        };
                                        let badge = format!("in {in_thread}");
                                        let bg = painter.layout_no_wrap(badge, mono(10.5), p.text_weak);
                                        let max_t = (rect.width() - 48.0 - bg.size().x).max(40.0);
                                        let tg = ellipsize(&painter, &label, prop(12.5), p.text, max_t);
                                        painter.galley(Pos2::new(ir.right() + 8.0, rect.center().y - tg.size().y * 0.5), tg, p.text);
                                        painter.galley(Pos2::new(rect.right() - 8.0 - bg.size().x, rect.center().y - bg.size().y * 0.5), bg, p.text_weak);
                                    }
                                }
                                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                    activate = Some(idx);
                                }
                            }
                        }
                    });
                });
        });
    if let Some(i) = activate {
        if let Some(hit) = hits.get(i) {
            match hit {
                SearchHit::Thread { thread_id, .. } => actions.push(UiAction::SelectThread(thread_id.clone())),
                SearchHit::Session { thread_id, session_id, .. } => {
                    actions.push(UiAction::SelectThread(thread_id.clone()));
                    actions.push(UiAction::FocusSession(session_id.clone()));
                }
                SearchHit::Subagent {
                    thread_id,
                    session_id,
                    subagent_id,
                    agent,
                    depth,
                    chain_path,
                    ..
                } => {
                    actions.push(UiAction::SelectThread(thread_id.clone()));
                    actions.push(UiAction::FocusSession(session_id.clone()));
                    actions.push(UiAction::SetReply(ReplyTarget {
                        thread_id: thread_id.clone(),
                        session_id: session_id.clone(),
                        subagent_id: Some(subagent_id.clone()),
                        depth: (*depth).max(1),
                        role_label: agent.clone(),
                        chain_path: if chain_path.is_empty() {
                            vec!["Orchestrator".into(), agent.clone()]
                        } else {
                            chain_path.clone()
                        },
                    }));
                }
            }
            close = true;
        }
    }
    if close {
        app.search_open = false;
        app.search_query.clear();
        app.search_index = 0;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_subagent_nodes(
    ui: &mut egui::Ui,
    icons: &mut IconSet,
    p: &Pal,
    nodes: &[SubagentNode],
    thread_id: &str,
    root_session_id: &str,
    ancestor_chain: &[String],
    viewport_w: f32,
    collapsed: &mut HashSet<String>,
    active_reply: Option<&ReplyTarget>,
    actions: &mut Vec<UiAction>,
) {
    let max_d = max_visual_depth(viewport_w);
    for node in nodes {
        let indent = effective_indent_px(node.depth, viewport_w);
        let is_collapsed = collapsed.contains(&node.id);
        let is_target = active_reply
            .map(|rt| rt.session_id == root_session_id && rt.subagent_id.as_deref() == Some(node.id.as_str()))
            .unwrap_or(false);
        let mut chain = ancestor_chain.to_vec();
        chain.push(node.agent.clone());

        ui.horizontal_top(|ui| {
            if indent > 0.0 {
                let (rail_rect, rail_resp) = ui.allocate_exact_size(Vec2::new(indent, 28.0), Sense::click());
                let rail_x = rail_rect.right() - 8.0;
                let rail_col = if is_target {
                    p.accent
                } else if rail_resp.hovered() {
                    p.text_weak
                } else {
                    p.border
                };
                ui.painter().line_segment(
                    [Pos2::new(rail_x, rail_rect.top()), Pos2::new(rail_x, rail_rect.bottom())],
                    Stroke::new(1.5_f32, rail_col),
                );
                if rail_resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Toggle subagent thread").clicked() {
                    if !collapsed.remove(&node.id) {
                        collapsed.insert(node.id.clone());
                    }
                }
            }
            ui.vertical(|ui| {
                let row_w = ui.available_width().max(40.0);
                ui.set_width(row_w);
                ui.set_max_width(row_w);
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(row_w, 28.0), Sense::click());
                let painter = ui.painter().clone();
                if is_target {
                    painter.rect(rect, CornerRadius::same(7), p.card, Stroke::new(1.0_f32, p.accent), StrokeKind::Inside);
                } else if resp.hovered() {
                    painter.rect_filled(rect, CornerRadius::same(7), p.card);
                }
                let chev = if node.children.is_empty() && node.result.is_empty() {
                    "chevron-right"
                } else if is_collapsed {
                    "chevron-right"
                } else {
                    "chevron-down"
                };
                icons.paint(ui.ctx(), &painter, chev, Rect::from_min_size(Pos2::new(rect.left() + 4.0, rect.center().y - 5.5), Vec2::splat(11.0)), p.text_weak);
                let phase_offset = (node.id.bytes().fold(0usize, |acc, b| acc.wrapping_add(b as usize)) % 12) as f32 * 0.25;
                paint_mini_automaton_indicator(
                    ui.ctx(),
                    &painter,
                    Pos2::new(rect.left() + 26.0, rect.center().y),
                    node.status.as_str(),
                    phase_offset,
                    p,
                );
                let overflow_tag = if node.depth > max_d { format!("↳ d{} · ", node.depth) } else { String::new() };
                let reply_reserve = 52.0;
                let head_txt = format!("{overflow_tag}{} · {} · {} step(s)", node.agent, node.status, node.steps);
                let hg = ellipsize(&painter, &head_txt, med(12.0), p.text, (rect.width() - 40.0 - reply_reserve).max(40.0));
                painter.galley(Pos2::new(rect.left() + 38.0, rect.center().y - hg.size().y * 0.5), hg, p.text);

                let c_rect = Rect::from_min_size(Pos2::new(rect.left() + 1.0, rect.center().y - 10.0), Vec2::new(18.0, 20.0));
                let c_resp = ui.interact(c_rect, ui.make_persistent_id(("sa_chev", root_session_id, &node.id)), Sense::click());
                let r_rect = Rect::from_min_size(Pos2::new(rect.right() - 48.0, rect.center().y - 10.0), Vec2::new(42.0, 20.0));
                let r_resp = ui.interact(r_rect, ui.make_persistent_id(("sa_reply", root_session_id, &node.id)), Sense::click());
                if r_resp.hovered() {
                    painter.rect_filled(r_rect, CornerRadius::same(5), p.selected);
                }
                painter.text(r_rect.center(), Align2::CENTER_CENTER, "Reply", med(11.0), if is_target { p.accent } else { p.text_weak });
                let chevron_clicked = c_resp.on_hover_cursor(CursorIcon::PointingHand).clicked();
                let reply_clicked = r_resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
                    || resp.on_hover_cursor(CursorIcon::PointingHand).clicked();
                if chevron_clicked {
                    if !collapsed.remove(&node.id) {
                        collapsed.insert(node.id.clone());
                    }
                } else if reply_clicked {
                    actions.push(UiAction::SetReply(ReplyTarget {
                        thread_id: thread_id.to_string(),
                        session_id: root_session_id.to_string(),
                        subagent_id: Some(node.id.clone()),
                        depth: node.depth.max(1),
                        role_label: node.agent.clone(),
                        chain_path: chain.clone(),
                    }));
                }

                if !is_collapsed {
                    if !node.result.trim().is_empty() {
                        let preview = redact_sensitive_preview(&first_chars(node.result.trim(), 180));
                        ui.horizontal_top(|ui| {
                            ui.add_space(30.0);
                            ui.vertical(|ui| {
                                let avail = ui.available_width().max(40.0);
                                ui.set_max_width(avail);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(preview).font(mono(11.5)).color(p.text_base),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                            });
                        });
                    }
                    if !node.children.is_empty() {
                        draw_subagent_nodes(
                            ui,
                            icons,
                            p,
                            &node.children,
                            thread_id,
                            root_session_id,
                            &chain,
                            viewport_w,
                            collapsed,
                            active_reply,
                            actions,
                        );
                    }
                }
            });
        });
    }
}

impl eframe::App for OmoDesktopApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let theme = self
            .snapshot
            .as_ref()
            .map(|s| s.theme.as_str())
            .unwrap_or("light");
        pal(theme).page.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.update_ui(ctx);
    }
}

impl OmoDesktopApp {
    fn update_ui(&mut self, ctx: &egui::Context) {
        self.icons.begin_frame();
        self.poll_worker();
        let alerts_changed = self.tick_triggers_at(omo_core::util::now_millis());
        if alerts_changed {
            self.refresh();
        }
        self.handle_resize(ctx);
        let running = self.active_running();
        if running || !self.runs.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        let watch_pending = self.apps.values().any(|a| {
            let ts = &a.session.trigger_state;
            ts.pending_since_ms.is_some() || !ts.open_alerts().is_empty()
        });
        if watch_pending {
            ctx.request_repaint_after(Duration::from_secs(1));
        }

        let theme = self
            .snapshot
            .as_ref()
            .map(|s| s.theme.clone())
            .unwrap_or_else(|| "light".to_string());
        let p = pal(&theme);
        if self.applied_theme != theme {
            apply_style(ctx, &p);
            self.applied_theme = theme.clone();
        }

        if let Some(err) = self.init_error.clone() {
            let mut retry = false;
            let mut copy = false;
            let mut quit = false;
            egui::CentralPanel::default()
                .frame(Frame::default().fill(p.page).inner_margin(Margin::same(24)))
                .show(ctx, |ui| {
                    ui.centered_and_justified(|ui| {
                        Frame::default()
                            .fill(p.panel)
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::same(20))
                            .show(ui, |ui| {
                                ui.set_max_width(520.0);
                                ui.label(RichText::new(format!("{APP_NAME} could not start")).font(med(17.0)).color(p.text));
                                ui.add_space(8.0);
                                ui.label(RichText::new("The workspace or session store could not be opened.").font(prop(13.0)).color(p.text_base));
                                ui.add_space(10.0);
                                Frame::default()
                                    .fill(p.card)
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::same(10))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(RichText::new(&err).font(mono(12.0)).color(p.danger));
                                    });
                                ui.add_space(12.0);
                                ui.horizontal(|ui| {
                                    if custom_button(ui, &p, "Retry", true, true).clicked() {
                                        retry = true;
                                    }
                                    if custom_button(ui, &p, "Copy error", false, true).clicked() {
                                        copy = true;
                                    }
                                    if custom_button(ui, &p, "Quit", false, true).clicked() {
                                        quit = true;
                                    }
                                });
                            });
                    });
                });
            if copy {
                ctx.copy_text(err.clone());
            }
            if retry {
                match App::new(&workspace_arg()) {
                    Ok(app) => {
                        let snap = build_snapshot(&app);
                        let sid = app.session.id.clone();
                        self.apps.clear();
                        self.apps.insert(sid.clone(), app);
                        self.active = sid;
                        self.snapshot = Some(snap);
                        self.init_error = None;
                        self.status = "Ready".to_string();
                    }
                    Err(e) => {
                        self.init_error = Some(e);
                    }
                }
            }
            if quit {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            return;
        }

        let mut actions: Vec<UiAction> = Vec::new();
        let mut toggle_right = false;
        let narrow = !ViewportClass::from_width(ctx.screen_rect().width()).docks_right_panel();
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if !matches!(self.pending_confirm.as_ref().map(|(_, a)| a), Some(UiAction::Close)) {
                self.pending_confirm = Some(("Quit Oh My OpenCode".to_string(), UiAction::Close));
            }
        }
        let trimmed_pre = self.input.trim().to_string();
        let slash_popup_open = trimmed_pre.starts_with('/')
            && !trimmed_pre.contains(' ')
            && trimmed_pre != self.slash_dismissed
            && !slash::suggestions(trimmed_pre.split_whitespace().next().unwrap_or("/")).is_empty()
            && self.pending_confirm.is_none()
            && !self.connect_open;
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            let esc = resolve_esc(EscSnapshot {
                pending_confirm: self.pending_confirm.is_some(),
                connect_modal: self.connect_open,
                help_or_diagram: self.show_help || self.show_diagram,
                menus: self.menu_open
                    || self.session_menu_open
                    || self.agent_menu_open
                    || self.overflow_menu_open
                    || self.tab_context_open.is_some()
                    || self.adding_project,
                search_palette: self.search_open || self.narrow_right_open,
                slash_popup_open,
                running,
                has_reply_target: self.reply_target.is_some(),
            });
            match esc {
                EscAction::CloseConfirm => self.pending_confirm = None,
                EscAction::CloseConnect => self.connect_open = false,
                EscAction::CloseHelpOrDiagram => {
                    if self.show_diagram {
                        self.show_diagram = false;
                    } else if self.show_help {
                        self.show_help = false;
                    }
                }
                EscAction::CloseMenus => {
                    let was_adding_project = self.adding_project;
                    self.session_menu_open = false;
                    self.menu_open = false;
                    self.agent_menu_open = false;
                    self.overflow_menu_open = false;
                    self.tab_context_open = None;
                    self.adding_project = false;
                    self.focus_project_input = false;
                    self.project_draft.clear();
                    if was_adding_project {
                        self.focus_composer = true;
                    }
                }
                EscAction::CloseSearch => {
                    if self.search_open {
                        self.search_open = false;
                        self.search_query.clear();
                        self.search_index = 0;
                    }
                    self.narrow_right_open = false;
                }
                EscAction::DismissSlashPopup => {
                    self.slash_dismissed = trimmed_pre;
                }
                EscAction::StopRun => self.request_stop(),
                EscAction::ClearReply => {
                    self.reply_target = None;
                    self.focus_composer = true;
                }
                EscAction::None => {}
            }
        }
        let cancel_key = egui::Id::new("confirm_modal_cancel_widget_id");
        let cancel_focused = self.pending_confirm.is_some()
            && ctx
                .data(|d| d.get_temp::<egui::Id>(cancel_key))
                .map(|id| ctx.memory(|m| m.has_focus(id)))
                .unwrap_or(false);
        let confirm_enter = self.pending_confirm.is_some()
            && !cancel_focused
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let modal_active = self.pending_confirm.is_some()
            || self.connect_open
            || self.search_open
            || self.show_help
            || self.show_diagram
            || self.menu_open
            || self.session_menu_open
            || self.agent_menu_open
            || self.overflow_menu_open
            || self.tab_context_open.is_some()
            || self.adding_project;
        if !modal_active && ctx.input(|i| i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::N)) {
            actions.push(UiAction::NewThread);
        }
        if !modal_active && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::K)) {
            actions.push(UiAction::OpenSearch);
        }
        if !modal_active && ctx.input(|i| i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::W)) {
            let tid = self.workspace_threads.active_thread_id.clone();
            actions.push(UiAction::CloseThread(tid));
        }
        if !modal_active && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Tab)) {
            if let Some(tid) = self.workspace_threads.cycle_thread(-1) {
                actions.push(UiAction::SelectThread(tid));
            }
        } else if !modal_active && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Tab)) {
            if let Some(tid) = self.workspace_threads.cycle_thread(1) {
                actions.push(UiAction::SelectThread(tid));
            }
        }
        if !modal_active
            && ctx.input(|i| i.pointer.hover_pos()).map(|pos| pos.y <= 44.0).unwrap_or(false)
        {
            let wheel = ctx.input(|i| i.raw_scroll_delta.x + i.raw_scroll_delta.y);
            if wheel.abs() > 1.0 {
                if let Some(tid) = self.workspace_threads.cycle_thread(if wheel > 0.0 { 1 } else { -1 }) {
                    actions.push(UiAction::SelectThread(tid));
                }
            }
        }
        if !modal_active && ctx.input(|i| i.modifiers.command && !i.modifiers.shift) {
            let digit_keys = [
                egui::Key::Num1, egui::Key::Num2, egui::Key::Num3,
                egui::Key::Num4, egui::Key::Num5, egui::Key::Num6,
                egui::Key::Num7, egui::Key::Num8, egui::Key::Num9,
            ];
            for (idx, k) in digit_keys.iter().enumerate() {
                if ctx.input(|i| i.key_pressed(*k)) {
                    if let Some(tid) = self.workspace_threads.jump_to_index(idx + 1) {
                        actions.push(UiAction::SelectThread(tid));
                    }
                    break;
                }
            }
        }

        egui::TopBottomPanel::top("titlebar")
            .show_separator_line(false)
            .exact_height(44.0)
            .frame(Frame::default().fill(p.page).inner_margin(Margin { left: 0, right: 0, top: 0, bottom: 0 }))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
                    let screen_w = ctx.screen_rect().width();
                    let compact_bar = screen_w < 460.0;
                    ui.add_space(if compact_bar { 4.0 } else { 14.0 });
                    let menu_btn = if compact_bar {
                        icon_button(ui, &mut self.icons, &p, "menu", 16.0, p.icon, 28.0)
                    } else {
                        nav_button(ui, &mut self.icons, &p, "menu")
                    };
                    let menu_x = menu_btn.rect.left();
                    if menu_btn.on_hover_text("Menu").clicked() {
                        self.menu_anchor = Pos2::new(menu_x, 42.0);
                        self.menu_open = !self.menu_open;
                        self.session_menu_open = false;
                        self.agent_menu_open = false;
                    }
                    let new_btn = if compact_bar {
                        icon_button(ui, &mut self.icons, &p, "grid-plus", 16.0, p.icon, 28.0)
                    } else {
                        nav_button(ui, &mut self.icons, &p, "grid-plus")
                    };
                    if new_btn.on_hover_text("Home / New thread (Ctrl+N)").clicked() {
                        actions.push(UiAction::NewThread);
                    }
                    let search_btn = if compact_bar {
                        icon_button(ui, &mut self.icons, &p, "magnifying-glass", 16.0, p.icon, 28.0)
                    } else {
                        nav_button(ui, &mut self.icons, &p, "magnifying-glass")
                    };
                    if search_btn.on_hover_text("Search threads (Ctrl+K)").clicked() {
                        actions.push(UiAction::OpenSearch);
                    }
                    ui.add_space(if compact_bar { 4.0 } else { 10.0 });
                    let win_btn_w = if compact_bar { 34.0 } else { 46.0 };
                    let controls_w = 3.0 * win_btn_w;
                    let drag_min = omo_desktop::tabs::drag_reserve(screen_w);
                    let plus_w = if compact_bar { 0.0 } else { 32.0 };
                    let overflow_w = 50.0;
                    let tab_budget = (ui.available_width() - controls_w - drag_min - 4.0).max(0.0);

                    let open_tabs: Vec<(String, String, bool, bool, bool, bool)> = self
                        .workspace_threads
                        .open_threads()
                        .into_iter()
                        .map(|t| {
                            let active = t.id == self.workspace_threads.active_thread_id;
                            let is_running = self.thread_is_running(&t.id);
                            let is_unread = !active && self.thread_is_unread(&t.id);
                            (t.id.clone(), t.title.clone(), active, t.pinned, is_running, is_unread)
                        })
                        .collect();
                    let overflow_reserve = if open_tabs.len() > 1 { overflow_w + 2.0 } else { 0.0 };
                    let max_tab_w = if compact_bar {
                        (tab_budget - overflow_reserve).clamp(64.0, 140.0)
                    } else if screen_w < 640.0 {
                        (tab_budget - overflow_reserve).clamp(74.0, 150.0)
                    } else {
                        200.0
                    };
                    let tab_widths: Vec<f32> = open_tabs
                        .iter()
                        .map(|(_, title, active, pinned, _, _)| {
                            measure_thread_tab_width(ui.painter(), title, *active, *pinned, max_tab_w) + 2.0
                        })
                        .collect();
                    let active_idx = open_tabs.iter().position(|t| t.2);
                    let strip = tab_strip_layout(&tab_widths, active_idx, tab_budget, plus_w, overflow_w, screen_w);

                    for idx in strip.visible_indices {
                        let (id, title, active, pinned, is_running, is_unread) = &open_tabs[idx];
                        let (sel_resp, close_clicked, mid_clicked) = thread_tab_pill(
                            ui,
                            &mut self.icons,
                            &p,
                            title,
                            *active,
                            *pinned,
                            *is_running,
                            *is_unread,
                            max_tab_w,
                        );
                        let tip = if *is_running {
                            format!("{title} — running in background")
                        } else if *pinned {
                            format!("{title} — pinned")
                        } else {
                            title.clone()
                        };
                        let sel_resp = sel_resp.on_hover_text(tip);
                        if sel_resp.secondary_clicked() {
                            self.tab_context_open = Some((id.clone(), sel_resp.interact_pointer_pos().unwrap_or(sel_resp.rect.left_bottom())));
                            self.menu_open = false;
                            self.overflow_menu_open = false;
                        } else if close_clicked || mid_clicked {
                            actions.push(UiAction::CloseThread(id.clone()));
                        } else if sel_resp.clicked() && !*active {
                            actions.push(UiAction::SelectThread(id.clone()));
                        }
                    }

                    if !strip.overflow_indices.is_empty() {
                        let hidden_running = strip.overflow_indices.iter().any(|&i| open_tabs[i].4);
                        let ov_label = format!("▾ +{}", strip.overflow_indices.len());
                        let ov_resp = toolbar_text_button(ui, &p, &ov_label, if hidden_running { p.accent } else { p.text_base }, true)
                            .on_hover_text(if hidden_running { "Hidden threads (at least one running)" } else { "More open threads" });
                        if ov_resp.clicked() {
                            self.overflow_menu_anchor = Pos2::new(ov_resp.rect.left(), 42.0);
                            self.overflow_menu_open = !self.overflow_menu_open;
                            self.menu_open = false;
                            self.tab_context_open = None;
                        }
                    }

                    if !compact_bar && ui.available_width() > controls_w + drag_min + 28.0 {
                        if icon_button(ui, &mut self.icons, &p, "plus", 15.0, p.icon, 28.0).on_hover_text("New thread (Ctrl+N)").clicked() {
                            actions.push(UiAction::NewThread);
                        }
                    }
                    let min_drag_floor = if compact_bar { 16.0 } else { drag_min };
                    let drag_w = (ui.available_width() - controls_w - 2.0).max(min_drag_floor);
                    let mut drag_sense = Sense::click_and_drag();
                    drag_sense -= Sense::FOCUSABLE;
                    let (_, drag) = ui.allocate_exact_size(Vec2::new(drag_w, 44.0), drag_sense);
                    if drag.drag_started() {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                    if drag.double_clicked() {
                        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(0.0, 0.0);
                        if window_button_sized(ui, &p, WinBtn::Close, win_btn_w, 44.0).clicked() {
                            actions.push(UiAction::ConfirmQuit);
                        }
                        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                        let max_kind = if maximized { WinBtn::Restore } else { WinBtn::Maximize };
                        if window_button_sized(ui, &p, max_kind, win_btn_w, 44.0).clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                        }
                        if window_button_sized(ui, &p, WinBtn::Minimize, win_btn_w, 44.0).clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                        }
                    });
                });
            });

        // Zero left sidebar — top tabs are the Threads.
        let show_right = if narrow { self.narrow_right_open } else { self.right_open };
        if show_right {
            let right_w = right_panel_width(ctx.screen_rect().width());
            if narrow {
                let screen = ctx.screen_rect();
                egui::Area::new(egui::Id::new("narrow_right_backdrop"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(Pos2::new(screen.left(), 44.0))
                    .show(ctx, |ui| {
                        let (rect, r) = ui.allocate_exact_size(
                            Vec2::new(screen.width(), (screen.height() - 44.0).max(1.0)),
                            Sense::click(),
                        );
                        ui.painter().rect_filled(rect, CornerRadius::same(0), modal_scrim(&p));
                        if r.clicked() || r.secondary_clicked() {
                            toggle_right = true;
                        }
                    });
                egui::Area::new(egui::Id::new("narrow_right_drawer"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(Pos2::new((screen.right() - right_w - 8.0).max(8.0), 46.0))
                    .show(ctx, |ui| {
                        ui.set_width(right_w);
                        ui.set_height((screen.height() - 54.0).max(120.0));
                        Frame::default()
                            .fill(p.page)
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin { left: 4, right: 8, top: 2, bottom: 8 })
                            .show(ui, |ui| {
                                self.right_panel_body(ui, &p, running, right_w, &mut toggle_right, &mut actions);
                            });
                    });
            } else {
                egui::SidePanel::right("right_panel")
                    .show_separator_line(false)
                    .resizable(false)
                    .exact_width(right_w)
                    .frame(Frame::default().fill(p.page).inner_margin(Margin { left: 4, right: 8, top: 2, bottom: 8 }))
                    .show(ctx, |ui| {
                        self.right_panel_body(ui, &p, running, right_w, &mut toggle_right, &mut actions);
                    });
            }
        }

        egui::CentralPanel::default()
            .frame(Frame::default().fill(p.page).inner_margin(Margin { left: 4, right: 4, top: 2, bottom: 8 }))
            .show(ctx, |ui| {
                panel_frame(&p)
                    .inner_margin(Margin::same(0))
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        let mut clear_error = false;
                        let mut retry_prompt: Option<String> = None;
                        let mut copy_error = false;

                        let active_tid = self.workspace_threads.active_thread_id.clone();
                        let active_thread_title = self
                            .workspace_threads
                            .get(&active_tid)
                            .map(|t| t.title.clone())
                            .unwrap_or_else(|| "New thread".to_string());
                        let linked_projects: Vec<String> = self
                            .workspace_threads
                            .get(&active_tid)
                            .map(|t| t.linked_projects.clone())
                            .unwrap_or_default();
                        let is_single_blank = self.thread_is_blank_only(&active_tid);
                        let stack_sids = self.thread_sessions(&active_tid);
                        let Some(snap) = self.snapshot.as_ref() else {
                            return;
                        };

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.add_space(16.0);
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 0.0);
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                            let hp = ui.painter().clone();
                            self.icons.paint(ui.ctx(), &hp, "branch", ir, p.text_weak);
                            let title_max = (ui.available_width() - 200.0).max(80.0);
                            let g = ellipsize(ui.painter(), &active_thread_title, med(13.5), p.text, title_max);
                            let (tr, _) = ui.allocate_exact_size(Vec2::new(g.size().x + 2.0, 22.0), Sense::hover());
                            ui.painter().galley(Pos2::new(tr.left(), tr.center().y - g.size().y * 0.5), g, p.text);
                            let dots = icon_button(ui, &mut self.icons, &p, "outline-dots", 16.0, p.icon, 28.0).on_hover_text("Thread & session menu");
                            if dots.clicked() {
                                let (ax, ay) = clamp_popover((dots.rect.left() - 150.0, 78.0), (232.0, 280.0), (ctx.screen_rect().width(), ctx.screen_rect().height()), 8.0);
                                self.session_menu_anchor = Pos2::new(ax, ay);
                                self.session_menu_open = !self.session_menu_open;
                                self.menu_open = false;
                                self.agent_menu_open = false;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if icon_button(ui, &mut self.icons, &p, "layout-right", 16.0, p.icon, 28.0).on_hover_text(if if narrow { self.narrow_right_open } else { self.right_open } { "Hide right panel" } else { "Show right panel" }).clicked() {
                                    toggle_right = true;
                                }
                                if running {
                                    ui.add_space(4.0);
                                    ring_spinner(ui, &p);
                                }
                            });
                        });
                        // Subtle calm linked-project chips directly below thread title.
                        ui.horizontal_wrapped(|ui| {
                            ui.add_space(16.0);
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                            let mut rm_proj: Option<String> = None;
                            for proj in &linked_projects {
                                let lbl = project_chip_label(proj);
                                if linked_project_chip(ui, &mut self.icons, &p, &lbl, linked_projects.len() > 1) {
                                    rm_proj = Some(proj.clone());
                                }
                            }
                            if let Some(p_name) = rm_proj {
                                self.workspace_threads.remove_linked_project(&active_tid, &p_name, omo_core::util::now_unix());
                                let _ = save_workspace_threads_atomic(&self.tabs_path, &self.workspace_threads);
                            }
                            if self.adding_project {
                                let pe = ui.add(
                                    egui::TextEdit::singleline(&mut self.project_draft)
                                        .id(egui::Id::new("add_project_input"))
                                        .desired_width(130.0)
                                        .font(mono(11.0))
                                        .hint_text("repo-name"),
                                );
                                if self.focus_project_input {
                                    pe.request_focus();
                                    self.focus_project_input = false;
                                } else {
                                    let enter_pressed = (pe.has_focus() || pe.lost_focus())
                                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                                    if enter_pressed {
                                        let added = self.project_draft.trim().to_string();
                                        if !added.is_empty() {
                                            self.workspace_threads.add_linked_project(&active_tid, &added, omo_core::util::now_unix());
                                            let _ = save_workspace_threads_atomic(&self.tabs_path, &self.workspace_threads);
                                        }
                                        self.project_draft.clear();
                                        self.adding_project = false;
                                        self.focus_composer = true;
                                    } else if pe.lost_focus() {
                                        self.project_draft.clear();
                                        self.adding_project = false;
                                    }
                                }
                            } else if toolbar_text_button(ui, &p, "+ Project", p.text_weak, true).on_hover_text("Link a project repository to this thread").clicked() {
                                self.adding_project = true;
                                self.focus_project_input = true;
                                self.project_draft.clear();
                            }
                        });
                        ui.add_space(6.0);

                        egui::TopBottomPanel::bottom("composer_dock")
                            .show_separator_line(false)
                            .frame(Frame::default().fill(p.panel).inner_margin(Margin { left: 12, right: 12, top: 2, bottom: 12 }))
                            .show_inside(ui, |ui| {
                                let Some(snap) = self.snapshot.as_ref() else {
                                    return;
                                };
                                if !self.follow && !snap.messages.is_empty() {
                                    ui.vertical_centered(|ui| {
                                        if custom_button(ui, &p, "Jump to latest ↓", false, true).clicked() {
                                            actions.push(UiAction::JumpLatest);
                                        }
                                    });
                                    ui.add_space(6.0);
                                }
                                if snap.credential_label.starts_with("MISSING") {
                                    Frame::default()
                                        .fill(if p.dark { rgb(0x2a2413) } else { rgb(0xfff8e6) })
                                        .stroke(Stroke::new(1.0_f32, p.warning))
                                        .corner_radius(CornerRadius::same(10))
                                        .inner_margin(Margin { left: 12, right: 12, top: 8, bottom: 8 })
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new("OpenRouter key missing").font(med(13.0)).color(p.warning));
                                                ui.label(RichText::new("Set OPENROUTER_API_KEY or run /doctor").font(prop(12.5)).color(p.text_base));
                                            });
                                        });
                                    ui.add_space(6.0);
                                }
                                let composer_id = egui::Id::new("omo_composer_input");
                                let focused = ui.memory(|mm| mm.has_focus(composer_id));
                                let trimmed_now = self.input.trim().to_string();
                                let showing_slash = trimmed_now.starts_with('/');
                                let prefix = trimmed_now.split_whitespace().next().unwrap_or("/").to_string();
                                let sugs: Vec<_> = if showing_slash && !trimmed_now.contains(' ') && trimmed_now != self.slash_dismissed {
                                    slash::suggestions(&prefix).into_iter().take(6).collect()
                                } else {
                                    Vec::new()
                                };
                                let popup_active = !sugs.is_empty() && !modal_active;
                                let mut slash_accept: Option<String> = None;
                                if popup_active {
                                    if self.slash_index >= sugs.len() {
                                        self.slash_index = 0;
                                    }
                                    if focused {
                                        let down = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
                                        let up = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
                                        let tab = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab));
                                        let enter = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                                        if down {
                                            self.slash_index = (self.slash_index + 1) % sugs.len();
                                        }
                                        if up {
                                            self.slash_index = (self.slash_index + sugs.len() - 1) % sugs.len();
                                        }
                                        if enter || tab {
                                            slash_accept = Some(format!("/{} ", sugs[self.slash_index].name));
                                        }
                                    }
                                } else {
                                    self.slash_index = 0;
                                    if !showing_slash {
                                        self.slash_dismissed.clear();
                                    }
                                }
                                if let Some(text) = slash_accept {
                                    self.input = text;
                                    self.focus_composer = true;
                                    self.slash_dismissed.clear();
                                    self.slash_index = 0;
                                }
                                let entered = focused && !popup_active && !modal_active && ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                                        || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)
                                });
                                let border = if focused { Stroke::new(1.5_f32, p.accent) } else { Stroke::new(1.0_f32, p.border_weak) };
                                let queued_now: Vec<QueuedFollowUp> = self.queued_by.get(&self.active).cloned().unwrap_or_default();
                                if !queued_now.is_empty() {
                                    let mut remove_q: Option<usize> = None;
                                    let mut dispatch_q = false;
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                                        ui.label(RichText::new(format!("Queued ({})", queued_now.len())).font(prop(12.5)).color(p.text_weak));
                                        for (qi, q) in queued_now.iter().enumerate() {
                                            let qlabel = q.display_label();
                                            let label = format!("{}  ×", first_chars(&qlabel, 28));
                                            if custom_button(ui, &p, &label, false, true).on_hover_text(format!("Remove queued message: {qlabel}")).clicked() {
                                                remove_q = Some(qi);
                                            }
                                        }
                                        if !running && custom_button(ui, &p, "Send next", true, true).on_hover_text("Dispatch the next queued follow-up now").clicked() {
                                            dispatch_q = true;
                                        }
                                    });
                                    if let Some(qi) = remove_q {
                                        if let Some(q) = self.queued_by.get_mut(&self.active) {
                                            if qi < q.len() {
                                                q.remove(qi);
                                            }
                                            if q.is_empty() {
                                                self.queued_by.remove(&self.active);
                                            }
                                        }
                                    } else if dispatch_q {
                                        actions.push(UiAction::DispatchNextQueued);
                                    }
                                    ui.add_space(4.0);
                                }
                                let comp_frame_rect = ui
                                    .horizontal(|ui| {
                                        let avail = ui.available_width();
                                        let w = avail.min(720.0);
                                        let extra = ((avail - w) * 0.5).max(0.0);
                                        ui.add_space(extra);
                                        ui.vertical(|ui| {
                                            ui.set_width(w);
                                            if let Some(rt) = self.reply_target.clone() {
                                                let via_handoff = rt.subagent_id.is_some() && rt.depth >= 2;
                                                if reply_target_shelf(ui, &mut self.icons, &p, &rt.display_label(), via_handoff) {
                                                    actions.push(UiAction::ClearReply);
                                                }
                                                ui.add_space(4.0);
                                            }
                                            Frame::default()
                                    .fill(if p.dark { p.card } else { p.panel })
                                    .stroke(border)
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin { left: 14, right: 12, top: 12, bottom: 8 })
                                    .shadow(egui::epaint::Shadow { offset: [0, 1], blur: 3, spread: 0, color: p.shadow })
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        let hint_text = if let Some(rt) = self.reply_target.as_ref() {
                                            format!("Reply to {}…", rt.display_label())
                                        } else if is_single_blank {
                                            "Ask anything, / for commands, @ for context…".to_string()
                                        } else {
                                            "Start a new Session Orchestrator in this thread, or click Reply above…".to_string()
                                        };
                                        let edit = egui::TextEdit::multiline(&mut self.input)
                                            .id(composer_id)
                                            .frame(false)
                                            .font(prop(14.0))
                                            .text_color(p.text)
                                            .hint_text(RichText::new(hint_text).color(p.text_weak))
                                            .desired_rows(1)
                                            .desired_width(f32::INFINITY)
                                            .margin(Margin::same(0));
                                        let resp = egui::ScrollArea::vertical()
                                            .id_salt("composer_scroll")
                                            .max_height(180.0)
                                            .show(ui, |ui| ui.add(edit))
                                            .inner;
                                        if self.focus_composer {
                                            resp.request_focus();
                                            self.focus_composer = false;
                                        }
                                        ui.add_space(10.0);
                                        let mut send_now = false;
                                        let mut queue_now = false;
                                        let mut stop_now = false;
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);
                                            if icon_button(ui, &mut self.icons, &p, "plus", 15.0, p.icon, 28.0).on_hover_text("Commands (/)").clicked() {
                                                actions.push(UiAction::SetInput("/".to_string()));
                                            }
                                            let agent_short = snap.active_agent_name.split(" - ").next().unwrap_or(snap.active_agent.as_str()).to_string();
                                            let agent_label = match self.reply_target.as_ref() {
                                                Some(rt) => rt.short_cue(),
                                                None => format!("New Session · {agent_short} ▾"),
                                            };
                                            let agent_fg = if self.reply_target.is_some() { p.accent } else { p.text_base };
                                            let agent_resp = toolbar_text_button(ui, &p, &agent_label, agent_fg, true).on_hover_text(
                                                if let Some(rt) = self.reply_target.as_ref() {
                                                    format!("Sticky reply target: {} (click [×] or idle Esc to return to New Session)", rt.display_label())
                                                } else {
                                                    format!("New Depth-0 Session Orchestrator · Role: {} (click to pick)", snap.active_agent_name)
                                                },
                                            );
                                            if agent_resp.clicked() {
                                                self.agent_menu_anchor = Pos2::new(agent_resp.rect.left(), agent_resp.rect.top() - 8.0);
                                                self.agent_menu_open = !self.agent_menu_open;
                                                self.menu_open = false;
                                                self.session_menu_open = false;
                                            }
                                            let provider_name = snap.model_id.split('/').next().filter(|s| !s.is_empty()).unwrap_or("openrouter");
                                            let model_tail = format!("{} / {}", provider_name, snap.model_display);
                                            let inline_w = composer_model_width(ui.available_width(), 150.0);
                                            if inline_w > 0.0 {
                                                ui.add_space(4.0);
                                                let mg = ellipsize(ui.painter(), &model_tail, prop(13.0), p.text_base, inline_w);
                                                let (mr, _) = ui.allocate_exact_size(Vec2::new(mg.size().x + 2.0, 22.0), Sense::hover());
                                                ui.painter().galley(Pos2::new(mr.left(), mr.center().y - mg.size().y * 0.5), mg, p.text_base);
                                            }
                                            let rlabel = if snap.effort_policy == "auto" {
                                                let le = snap.last_effort.as_str();
                                                if le.is_empty() || le == "auto" {
                                                    "Auto".to_string()
                                                } else {
                                                    format!("Auto · {}", effort_label(le))
                                                }
                                            } else {
                                                effort_label(&snap.effort_policy)
                                            };
                                            let rtip = if running {
                                                "Turn running — press Esc to stop".to_string()
                                            } else if snap.effort_policy == "auto" {
                                                format!("Autonomous effort — picked per turn from the active role + task difficulty (last: {}). Click to cycle; /thinking auto resets.", snap.last_effort)
                                            } else {
                                                format!("Effort pinned to {}. Click to cycle; /thinking auto returns to autonomous.", snap.effort_policy)
                                            };
                                            if toolbar_text_button(ui, &p, &rlabel, p.text_base, !running).on_hover_text(rtip).clicked() {
                                                let mut levels: Vec<&str> = vec!["auto"];
                                                levels.extend_from_slice(model::REASONING_LEVELS);
                                                let pos = levels.iter().position(|l| *l == snap.effort_policy.as_str()).unwrap_or(0);
                                                let next = levels[(pos + 1) % levels.len()];
                                                actions.push(UiAction::Slash(format!("/thinking {next}")));
                                            }
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                let has_draft = !self.input.trim().is_empty();
                                                let (rect, btn_resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                                                let painter = ui.painter().clone();
                                                let (fill, icon_name, icon_color, icon_size) = if running {
                                                    if has_draft {
                                                        (p.send_enabled, "arrow-up", p.send_fg, 15.0)
                                                    } else {
                                                        (p.send_enabled, "stop", p.send_fg, 13.0)
                                                    }
                                                } else if has_draft {
                                                    (p.send_enabled, "arrow-up", p.send_fg, 15.0)
                                                } else {
                                                    // p.text keeps the disabled arrow at >=4.5:1 on p.send_disabled in both themes.
                                                    (p.send_disabled, "arrow-up", p.text, 15.0)
                                                };
                                                painter.rect_filled(rect, CornerRadius::same(6), fill);
                                                let ir = Rect::from_center_size(rect.center(), Vec2::splat(icon_size));
                                                self.icons.paint(ui.ctx(), &painter, icon_name, ir, icon_color);
                                                let clicked = btn_resp.clicked();
                                                let tip = if running {
                                                    if has_draft { "Queue message (Enter)" } else { "Stop (Esc)" }
                                                } else {
                                                    "Send (Enter)"
                                                };
                                                let _ = btn_resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip);
                                                if clicked {
                                                    if running {
                                                        if has_draft {
                                                            queue_now = true;
                                                        } else {
                                                            stop_now = true;
                                                        }
                                                    } else if has_draft {
                                                        send_now = true;
                                                    }
                                                }
                                            });
                                        });
                                        if entered && running && !self.input.trim().is_empty() {
                                            let draft_low = self.input.trim_start().to_ascii_lowercase();
                                            if draft_low.starts_with('/') {
                                                let text = std::mem::take(&mut self.input);
                                                actions.push(UiAction::Slash(text.trim().to_string()));
                                            } else if self.reply_target.is_none() {
                                                // Directive: top-level Enter with no reply target spawns a parallel
                                                // Depth-0 Session Orchestrator immediately — NEVER queues behind old run!
                                                let text = std::mem::take(&mut self.input);
                                                let trimmed = text.trim().to_string();
                                                if !trimmed.is_empty() {
                                                    actions.push(UiAction::Prompt(trimmed));
                                                }
                                            } else {
                                                queue_now = true;
                                            }
                                        }
                                        if queue_now {
                                            let text = self.input.trim().to_string();
                                            if !text.is_empty() {
                                                // Route through the truth table so queued subagent replies stay typed
                                                // and replies to an idle peer dispatch immediately.
                                                actions.push(UiAction::Prompt(text));
                                                self.input.clear();
                                            }
                                        }
                                        if stop_now {
                                            actions.push(UiAction::Stop);
                                        }
                                        if (entered && !running && !self.input.trim().is_empty()) || send_now {
                                            let text = std::mem::take(&mut self.input);
                                            let trimmed = text.trim().to_string();
                                            if trimmed.starts_with('/') {
                                                actions.push(UiAction::Slash(trimmed));
                                            } else if !trimmed.is_empty() {
                                                actions.push(UiAction::Prompt(trimmed));
                                            }
                                        }
                                            })
                                            .response
                                            .rect
                                        })
                                        .inner
                                    })
                                    .inner;
                                self.composer_rect = comp_frame_rect;
                                if popup_active {
                                    let anchor = self.composer_rect;
                                    let screen = ui.ctx().screen_rect();
                                    let pop_h = 12.0 + sugs.len() as f32 * 32.0;
                                    let max_pop_w = (screen.width() - 16.0).max(200.0);
                                    let w = anchor.width().min(620.0).min(max_pop_w).max(200.0);
                                    let (px, py) = clamp_popover((anchor.left(), anchor.top() - 8.0 - pop_h), (w, pop_h), (screen.width(), screen.height()), 8.0);
                                    let pos = Pos2::new(px, py);
                                    egui::Area::new(egui::Id::new("slash_popup"))
                                        .order(egui::Order::Foreground)
                                        .fixed_pos(pos)
                                        .show(ui.ctx(), |ui| {
                                            Frame::default()
                                                .fill(p.panel)
                                                .stroke(Stroke::new(1.0_f32, p.border_weak))
                                                .corner_radius(CornerRadius::same(12))
                                                .inner_margin(Margin::same(6))
                                                .shadow(egui::epaint::Shadow { offset: [0, 4], blur: 12, spread: 0, color: p.shadow })
                                                .show(ui, |ui| {
                                                    ui.set_width(w - 12.0);
                                                    for (idx, s) in sugs.iter().enumerate() {
                                                        let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
                                                        let painter = ui.painter().clone();
                                                        if idx == self.slash_index {
                                                            painter.rect_filled(rect, CornerRadius::same(8), p.selected);
                                                        }
                                                        let ir = Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.center().y - 7.0), Vec2::splat(14.0));
                                                        self.icons.paint(ui.ctx(), &painter, "prompt", ir, p.text_base);
                                                        let name = format!("/{}", s.name);
                                                        painter.text(Pos2::new(rect.left() + 30.0, rect.center().y), Align2::LEFT_CENTER, &name, mono(13.0), p.text);
                                                        let name_w = painter.layout_no_wrap(name, mono(13.0), p.text).size().x;
                                                        let args_x = rect.left() + 30.0 + name_w + 10.0;
                                                        let args_g = ellipsize(&painter, s.args, prop(12.5), p.text_weak, (rect.width() * 0.26).max(30.0));
                                                        let args_w = args_g.size().x;
                                                        let args_h = args_g.size().y;
                                                        painter.galley(Pos2::new(args_x, rect.center().y - args_h * 0.5), args_g, p.text_weak);
                                                        let summary_x = args_x + args_w + 12.0;
                                                        let max_sum = (rect.right() - 10.0 - summary_x).max(30.0);
                                                        let sum_g = ellipsize(&painter, &s.summary, prop(12.5), p.text_weak, max_sum);
                                                        painter.galley(Pos2::new(rect.right() - 10.0 - sum_g.size().x, rect.center().y - sum_g.size().y * 0.5), sum_g, p.text_weak);
                                                        if r.hovered() {
                                                            self.slash_index = idx;
                                                        }
                                                        if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                                            actions.push(UiAction::SetInput(format!("/{} ", s.name)));
                                                        }
                                                    }
                                                });
                                        });
                                }
                            });

                        let col_w = ((ui.available_width() - 32.0).min(696.0)).max(200.0);
                        let side = ((ui.available_width() - col_w) * 0.5).max(8.0);
                        let jump_now = self.jump_to_latest;
                        let mut scroll_area = egui::ScrollArea::vertical()
                            .id_salt(("chat_scroll", snap.session_id.as_str()))
                            .auto_shrink([false, false])
                            .stick_to_bottom(self.follow);
                        if jump_now {
                            scroll_area = scroll_area.animated(false);
                        }
                        let scroll_out = scroll_area
                            .show(ui, |ui| {
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    ui.add_space(side);
                                    ui.vertical(|ui| {
                                        ui.set_width(col_w);
                                        ui.set_max_width(col_w);
                                        let viewport_w = ctx.screen_rect().width();

                                        if !is_single_blank {
                                            // Vertical stack of peer Depth-0 Session Orchestrators above the active card.
                                            for sid in &stack_sids {
                                                if sid == &snap.session_id {
                                                    continue;
                                                }
                                                let mut otitle = String::new();
                                                let mut ostate = String::new();
                                                let mut omsgs = 0usize;
                                                let mut osa_count = 0usize;
                                                let mut oharness = HarnessKind::Moore;
                                                let mut olast_u: Option<String> = None;
                                                let mut olast_a: Option<String> = None;
                                                let mut found = false;
                                                if let Some(other_app) = self.apps.get(sid) {
                                                    found = true;
                                                    oharness = load_session_thread_meta(&other_app.session.meta).harness;
                                                    otitle = other_app.session.title.clone();
                                                    ostate = other_app.session.automaton.state.as_str().to_string();
                                                    omsgs = other_app.session.messages.len();
                                                    osa_count = other_app.subagents.len();
                                                    olast_u = other_app
                                                        .session
                                                        .messages
                                                        .iter()
                                                        .rev()
                                                        .find(|m| m.role == "user")
                                                        .map(|m| first_chars(&m.content, 120));
                                                    olast_a = other_app
                                                        .session
                                                        .messages
                                                        .iter()
                                                        .rev()
                                                        .find(|m| m.role == "assistant" && !m.content.trim().is_empty())
                                                        .map(|m| first_chars(&m.content, 160));
                                                } else if let Some(run) = self.runs.get(sid) {
                                                    found = true;
                                                    oharness = run.harness;
                                                    otitle = if run.title.is_empty() {
                                                        "New session".to_string()
                                                    } else {
                                                        run.title.clone()
                                                    };
                                                    ostate = "running".to_string();
                                                    if let Some((_, Some(info))) = self.disk_session_cache.get(sid) {
                                                        omsgs = info.messages;
                                                        if otitle == "New session" {
                                                            otitle = info.title.clone();
                                                        }
                                                    }
                                                    let live = omo_desktop::ui_state::joined_live_text(&run.live_segments);
                                                    if !live.trim().is_empty() {
                                                        olast_a = Some(first_chars(live.trim(), 160));
                                                    } else if !run.live_stream.trim().is_empty() {
                                                        olast_a = Some(first_chars(run.live_stream.trim(), 160));
                                                    } else {
                                                        olast_a = Some(first_chars(&run.status, 160));
                                                    }
                                                } else if let Some((_, Some(info))) = self.disk_session_cache.get(sid) {
                                                    found = true;
                                                    oharness = info.harness;
                                                    otitle = info.title.clone();
                                                    ostate = "persisted".to_string();
                                                    omsgs = info.messages;
                                                }
                                                if !found {
                                                    continue;
                                                }
                                                let orunning = self.runs.contains_key(sid);
                                                let oexpanded = self.expanded_sessions.contains(sid);
                                                let otarget = self.reply_target.as_ref().map(|r| r.session_id == *sid && r.subagent_id.is_none()).unwrap_or(false);
                                                let oopts: Vec<OptimisticReply> = self
                                                    .optimistic_replies
                                                    .iter()
                                                    .filter(|r| r.session_id == *sid)
                                                    .cloned()
                                                    .collect();
                                                Frame::default()
                                                    .fill(p.panel)
                                                    .stroke(Stroke::new(1.0_f32, if otarget { p.accent } else { p.border_weak }))
                                                    .corner_radius(CornerRadius::same(10))
                                                    .inner_margin(Margin { left: 12, right: 12, top: 8, bottom: 8 })
                                                    .show(ui, |ui| {
                                                        ui.set_width(ui.available_width());
                                                        ui.horizontal(|ui| {
                                                            let chev = if oexpanded { "chevron-down" } else { "chevron-right" };
                                                            if icon_button(ui, &mut self.icons, &p, chev, 12.0, p.text_weak, 22.0).clicked() {
                                                                if !self.expanded_sessions.remove(sid) {
                                                                    self.expanded_sessions.insert(sid.clone());
                                                                }
                                                            }
                                                            let (bir, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                                            let bp = ui.painter().clone();
                                                            harness_letter_badge(&bp, bir, oharness.badge_letter(), &p);
                                                            status_dot(ui, if orunning { p.accent } else { p.success });
                                                            let head = format!("Session · Orchestrator · {}", first_chars(&otitle, 44));
                                                            if toolbar_text_button(ui, &p, &head, p.text, true).on_hover_text("Focus this Session Orchestrator").clicked() {
                                                                actions.push(UiAction::FocusSession(sid.clone()));
                                                            }
                                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                if custom_button(ui, &p, "Reply", false, true).clicked() {
                                                                    actions.push(UiAction::SetReply(ReplyTarget {
                                                                        thread_id: active_tid.clone(),
                                                                        session_id: sid.clone(),
                                                                        subagent_id: None,
                                                                        depth: 0,
                                                                        role_label: "Orchestrator".into(),
                                                                        chain_path: vec![oharness.label().into(), "Orchestrator".into()],
                                                                    }));
                                                                }
                                                                ui.label(RichText::new(format!("{ostate} · {omsgs} msgs · {osa_count} agents")).font(mono(11.0)).color(p.text_weak));
                                                            });
                                                        });
                                                        if oexpanded {
                                                            if let Some(last_u) = &olast_u {
                                                                ui.add_space(4.0);
                                                                ui.add(egui::Label::new(RichText::new(last_u).font(prop(12.5)).color(p.text_base)).wrap());
                                                            }
                                                            if let Some(last_a) = &olast_a {
                                                                ui.add_space(2.0);
                                                                ui.add(egui::Label::new(RichText::new(last_a).font(prop(12.5)).color(p.text_weak)).wrap());
                                                            }
                                                        }
                                                        for opt in &oopts {
                                                            ui.add_space(4.0);
                                                            Frame::default()
                                                                .fill(p.card)
                                                                .stroke(Stroke::new(1.0_f32, p.accent))
                                                                .corner_radius(CornerRadius::same(8))
                                                                .inner_margin(Margin { left: 10, right: 10, top: 6, bottom: 6 })
                                                                .show(ui, |ui| {
                                                                    ui.set_max_width(ui.available_width().max(40.0));
                                                                    ui.add(egui::Label::new(RichText::new(format!("Sending to {}…", opt.role_label)).font(med(11.5)).color(p.accent)).wrap());
                                                                    ui.add(egui::Label::new(RichText::new(&opt.prompt).font(prop(13.0)).color(p.text)).wrap());
                                                                });
                                                        }
                                                    });
                                                ui.add_space(8.0);
                                            }
                                        }

                                        // Active Depth-0 Session Orchestrator card header (only shown when non-empty).
                                        if !is_single_blank {
                                            let active_meta = self.apps.get(&snap.session_id).map(|a| load_session_thread_meta(&a.session.meta));
                                            let active_harness = active_meta.map(|m| m.harness).unwrap_or(HarnessKind::Moore);
                                            let is_root_target = self.reply_target.as_ref().map(|r| r.session_id == snap.session_id && r.subagent_id.is_none()).unwrap_or(false);
                                            let tool_count = snap.messages.iter().filter(|m| m.role == "tool").count();
                                            let live_extra_sa = self
                                                .live_registry
                                                .session_map(&snap.session_id)
                                                .map(|m| {
                                                    let known: HashSet<&str> = snap.subagents.iter().map(|r| r.id.as_str()).collect();
                                                    m.keys().filter(|lid| !known.contains(lid.as_str())).count()
                                                })
                                                .unwrap_or(0);
                                            let sa_count = snap.subagents.len() + live_extra_sa;
                                            let state_label = if running { "running" } else { snap.moore_state.as_str() };
                                            ui.horizontal(|ui| {
                                                let (bir, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                                let bp = ui.painter().clone();
                                                harness_letter_badge(&bp, bir, active_harness.badge_letter(), &p);
                                                status_dot(ui, if running { p.accent } else if snap.moore_state == "error" { p.danger } else { p.success });
                                                ui.label(RichText::new("Session · Orchestrator").font(med(12.5)).color(p.text));
                                                ui.label(RichText::new(format!("· {} · {} · {} agents · {} tools", active_harness.label(), state_label, sa_count, tool_count)).font(mono(11.0)).color(p.text_weak));
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    if custom_button(ui, &p, if is_root_target { "Replying" } else { "Reply" }, is_root_target, true).clicked() {
                                                        actions.push(UiAction::SetReply(ReplyTarget {
                                                            thread_id: active_tid.clone(),
                                                            session_id: snap.session_id.clone(),
                                                            subagent_id: None,
                                                            depth: 0,
                                                            role_label: snap.active_agent_name.split(" - ").next().unwrap_or("Orchestrator").into(),
                                                            chain_path: vec![active_harness.label().into(), "Orchestrator".into()],
                                                        }));
                                                    }
                                                });
                                            });
                                            ui.add_space(6.0);
                                        }

                                        if snap.messages.is_empty() {
                                            ui.add_space(48.0);
                                            ui.vertical_centered(|ui| {
                                                ui.label(RichText::new("What are you working on?").font(bold(22.0)).color(p.text));
                                                ui.add_space(6.0);
                                                ui.label(RichText::new(APP_TAGLINE).font(prop(13.0)).color(p.text_base));
                                                ui.add_space(8.0);
                                                ui.horizontal(|ui| {
                                                    let total = 320.0;
                                                    let left = ((ui.available_width() - total) * 0.5).max(0.0);
                                                    ui.add_space(left);
                                                    status_dot(ui, p.success);
                                                    ui.label(RichText::new(format!("{} · only model", snap.model_display)).font(prop(12.5)).color(p.text_base));
                                                });
                                            });
                                            ui.add_space(20.0);
                                            for (label, cmd) in [
                                                ("Set a goal", "/goal "),
                                                ("Refactor a file or module", "/refactor "),
                                                ("Execute a work plan", "/ulw-execute "),
                                                ("Adversarial planning", "/hyperplan "),
                                                ("See every command", "/help"),
                                            ] {
                                                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::click());
                                                if resp.hovered() {
                                                    ui.painter().rect_filled(rect, CornerRadius::same(8), p.card);
                                                }
                                                let painter = ui.painter().clone();
                                                if resp.has_focus() {
                                                    focus_ring(&painter, rect, 8.0, &p);
                                                }
                                                let ir = Rect::from_min_size(Pos2::new(rect.left() + 10.0, rect.center().y - 8.0), Vec2::splat(16.0));
                                                self.icons.paint(ui.ctx(), &painter, "prompt", ir, p.text_base);
                                                painter.text(Pos2::new(rect.left() + 36.0, rect.center().y), Align2::LEFT_CENTER, label, prop(13.5), p.text);
                                                painter.text(Pos2::new(rect.right() - 10.0, rect.center().y), Align2::RIGHT_CENTER, cmd, mono(12.0), p.text_weak);
                                                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                                    actions.push(UiAction::SetInput(cmd.to_string()));
                                                }
                                            }
                                        }

                                        if snap.goal_active || snap.goal_paused {
                                            ui.add_space(2.0);
                                            card_frame(&p).show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.label(RichText::new("Goal").font(prop(13.0)).color(p.text_weak));
                                                ui.add_space(6.0);
                                                ui.horizontal(|ui| {
                                                    status_dot(ui, if snap.goal_active { p.success } else { p.warning });
                                                    ui.label(RichText::new(first_chars(&snap.goal_line, 90)).font(prop(13.0)).color(p.text));
                                                });
                                                ui.add_space(8.0);
                                                ui.horizontal(|ui| {
                                                    let can = !running;
                                                    if custom_button(ui, &p, if snap.goal_active { "Pause" } else { "Resume" }, false, can).clicked() {
                                                        actions.push(UiAction::Slash(if snap.goal_active { "/goal pause".into() } else { "/goal resume".into() }));
                                                    }
                                                    if custom_button(ui, &p, "Clear", false, can).clicked() {
                                                        actions.push(UiAction::Slash("/stop-continuation".into()));
                                                    }
                                                    if custom_button(ui, &p, "Handoff", false, can).clicked() {
                                                        actions.push(UiAction::Slash("/handoff".into()));
                                                    }
                                                });
                                            });
                                            ui.add_space(12.0);
                                        }

                                        let mut tool_occ: HashMap<String, usize> = HashMap::new();
                                        for (mi, m) in snap.messages.iter().enumerate() {
                                            match m.role.as_str() {
                                                "system" => continue,
                                                "user" => {
                                                    let max_bubble_w = (col_w * 0.82).min(570.5).max(120.0);
                                                    let inner_max_w = (max_bubble_w - 24.0).max(96.0);
                                                    let measured_w = ui
                                                        .painter()
                                                        .layout(m.content.clone(), prop(14.0), p.text, inner_max_w)
                                                        .size()
                                                        .x
                                                        .min(inner_max_w)
                                                        .max(16.0);
                                                    let bubble_w = (measured_w + 24.0).min(col_w);
                                                    let left_pad = (col_w - bubble_w).max(0.0);
                                                    ui.horizontal_top(|ui| {
                                                        ui.spacing_mut().item_spacing.x = 0.0;
                                                        if left_pad > 0.0 {
                                                            ui.add_space(left_pad);
                                                        }
                                                        Frame::default()
                                                            .fill(p.user_bubble)
                                                            .corner_radius(CornerRadius::same(10))
                                                            .inner_margin(Margin { left: 12, right: 12, top: 8, bottom: 8 })
                                                            .show(ui, |ui| {
                                                                ui.vertical(|ui| {
                                                                    ui.set_width(measured_w);
                                                                    ui.set_max_width(inner_max_w);
                                                                    ui.add(
                                                                        egui::Label::new(
                                                                            RichText::new(&m.content).font(prop(14.0)).color(p.text),
                                                                        )
                                                                        .wrap()
                                                                        .selectable(true),
                                                                    );
                                                                });
                                                            });
                                                    });
                                                    let prev_user = mi > 0 && snap.messages[mi - 1].role == "user";
                                                    ui.add_space(if prev_user { 4.0 } else { 8.0 });
                                                }
                                                "assistant" => {
                                                    if !m.content.trim().is_empty() {
                                                        let msg_key = format!("{}:{}", snap.session_id, mi);
                                                        render_markdown_cached(ui, &p, &mut self.icons, &mut self.md_cache, m.content.trim(), &msg_key, &mut self.expanded_thinks);
                                                    } else if !m.tool_calls.is_empty() {
                                                        let names: Vec<&str> = m.tool_calls.iter().map(|t| t.name.as_str()).collect();
                                                        ui.label(
                                                            RichText::new(format!("Tool: {}", names.join(", ")))
                                                                .font(prop(12.5))
                                                                .color(p.text_weak),
                                                        );
                                                        ui.add_space(6.0);
                                                    }
                                                }
                                                "tool" => {
                                                    let name = m.name.clone().unwrap_or_else(|| "tool".into());
                                                    let occ = {
                                                        let e = tool_occ.entry(format!("{}:{}", m.at, name)).or_insert(0);
                                                        let cur = *e;
                                                        *e += 1;
                                                        cur
                                                    };
                                                    let tkey = tool_node_key(&snap.session_id, m.tool_call_id.as_deref(), m.at, &name, occ);
                                                    let expanded = self.expanded_tools.contains(&tkey);
                                                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
                                                    let painter = ui.painter().clone();
                                                    if resp.hovered() {
                                                        painter.rect_filled(rect, CornerRadius::same(8), p.card);
                                                    }
                                                    if resp.has_focus() {
                                                        focus_ring(&painter, rect, 8.0, &p);
                                                    }
                                                    let chev = if expanded { "chevron-down" } else { "chevron-right" };
                                                    self.icons.paint(ui.ctx(), &painter, chev, Rect::from_min_size(Pos2::new(rect.left() + 4.0, rect.center().y - 6.0), Vec2::splat(12.0)), p.text_weak);
                                                    self.icons.paint(ui.ctx(), &painter, "terminal", Rect::from_min_size(Pos2::new(rect.left() + 22.0, rect.center().y - 7.0), Vec2::splat(14.0)), p.text_base);
                                                    let name_g = painter.layout_no_wrap(name.clone(), med(13.0), p.text);
                                                    let name_x = rect.left() + 42.0;
                                                    let name_w = name_g.size().x;
                                                    painter.galley(Pos2::new(name_x, rect.center().y - name_g.size().y * 0.5), name_g, p.text);
                                                    let sum_x = name_x + name_w + 10.0;
                                                    let avail = (rect.right() - 8.0 - sum_x).max(40.0);
                                                    let summary = format!("· {}", m.content.trim());
                                                    let g = ellipsize(&painter, &summary, mono(12.0), p.text_weak, avail);
                                                    painter.galley(Pos2::new(sum_x, rect.center().y - g.size().y * 0.5), g, p.text_weak);
                                                    let row = resp.on_hover_cursor(CursorIcon::PointingHand);
                                                    let row = if m.content.trim().is_empty() { row } else { row.on_hover_text(m.content.trim()) };
                                                    if row.clicked() {
                                                        if !self.expanded_tools.remove(&tkey) {
                                                            self.expanded_tools.insert(tkey);
                                                        }
                                                    }
                                                    if expanded {
                                                        let mut copy_clicked = false;
                                                        Frame::default()
                                                            .fill(p.code_bg)
                                                            .stroke(Stroke::new(1.0_f32, p.border_weak))
                                                            .corner_radius(CornerRadius::same(10))
                                                            .inner_margin(Margin { left: 16, right: 16, top: 12, bottom: 10 })
                                                            .show(ui, |ui| {
                                                                ui.set_width(ui.available_width());
                                                                let mut job = egui::text::LayoutJob::default();
                                                                job.wrap.max_width = ui.available_width();
                                                                job.append(m.content.trim_end(), 0.0, egui::TextFormat { font_id: mono(13.0), color: p.text, line_height: Some(20.0), ..Default::default() });
                                                                ui.add(egui::Label::new(egui::WidgetText::LayoutJob(job)).selectable(true));
                                                                ui.add_space(4.0);
                                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                    if custom_button(ui, &p, "Copy", false, true).clicked() {
                                                                        copy_clicked = true;
                                                                    }
                                                                });
                                                            });
                                                        if copy_clicked {
                                                            ui.ctx().copy_text(m.content.clone());
                                                        }
                                                    }
                                                    ui.add_space(6.0);
                                                }
                                                _ => {}
                                            }
                                        }

                                        if running {
                                            let segs: Vec<LiveSegment> = self.runs.get(&self.active).map(|r| r.live_segments.clone()).unwrap_or_default();
                                            for (si, seg) in segs.iter().enumerate() {
                                                match seg {
                                                    LiveSegment::Thinking(t) if !t.trim().is_empty() => {
                                                        let skey = format!("{}:live:think:{si}", snap.session_id);
                                                        render_markdown_cached(ui, &p, &mut self.icons, &mut self.md_cache, &format!("<think>{}</think>", t.trim()), &skey, &mut self.expanded_thinks);
                                                    }
                                                    LiveSegment::Text(t) if !t.trim().is_empty() => {
                                                        let skey = format!("{}:live:text:{si}", snap.session_id);
                                                        render_markdown_cached(ui, &p, &mut self.icons, &mut self.md_cache, t.trim(), &skey, &mut self.expanded_thinks);
                                                    }
                                                    LiveSegment::Tool { name, output } => {
                                                        Frame::default()
                                                            .fill(p.card)
                                                            .corner_radius(CornerRadius::same(10))
                                                            .inner_margin(Margin { left: 12, right: 12, top: 8, bottom: 8 })
                                                            .show(ui, |ui| {
                                                                ui.set_width(ui.available_width());
                                                                let text = if output.trim().is_empty() {
                                                                    format!("{name}  ·  running...")
                                                                } else {
                                                                    format!("{name}  ·  {}", output.trim())
                                                                };
                                                                let row = ui.horizontal(|ui| {
                                                                    let (ir, _) = ui.allocate_exact_size(Vec2::new(14.0, 18.0), Sense::hover());
                                                                    let painter = ui.painter().clone();
                                                                    self.icons.paint(ui.ctx(), &painter, "terminal", Rect::from_center_size(ir.center(), Vec2::splat(13.0)), p.text_weak);
                                                                    let avail = (ui.available_width() - 4.0).max(60.0);
                                                                    let g = ellipsize(&painter, &text, mono(12.0), p.text_base, avail);
                                                                    let gw = g.size().x.min(avail);
                                                                    let gh = g.size().y;
                                                                    let (tr, _) = ui.allocate_exact_size(Vec2::new(gw, 18.0), Sense::hover());
                                                                    let clip = painter.clip_rect().intersect(tr);
                                                                    painter.with_clip_rect(clip).galley(Pos2::new(tr.left(), tr.center().y - gh * 0.5), g, p.text_base);
                                                                });
                                                                row.response.on_hover_text(text.as_str());
                                                            });
                                                        ui.add_space(6.0);
                                                    }
                                                    _ => {}
                                                }
                                            }
                                        }

                                        if let Some(err) = &self.error_state.error {
                                            ui.add_space(6.0);
                                            Frame::default()
                                                .fill(if p.dark { rgb(0x2a1414) } else { rgb(0xfef2f0) })
                                                .stroke(Stroke::new(1.0_f32, p.danger))
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(Margin::same(12))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.label(RichText::new("Request failed").font(med(13.0)).color(p.danger));
                                                    ui.add_space(4.0);
                                                    ui.add(egui::Label::new(RichText::new(err).font(prop(13.0)).color(p.text)).selectable(true));
                                                    ui.add_space(8.0);
                                                    ui.horizontal(|ui| {
                                                        if self.error_state.can_retry() {
                                                            if let Some(prompt) = self.error_state.failed_prompt.clone() {
                                                                if custom_button(ui, &p, "Retry", true, !running).on_hover_text(if running { "Turn running — press Esc to stop" } else { "Retry the failed turn" }).clicked() {
                                                                    retry_prompt = Some(prompt);
                                                                }
                                                            }
                                                        }
                                                        if custom_button(ui, &p, "Copy error", false, true).clicked() {
                                                            copy_error = true;
                                                        }
                                                        if custom_button(ui, &p, "Dismiss", false, true).clicked() {
                                                            clear_error = true;
                                                        }
                                                    });
                                                });
                                            ui.add_space(8.0);
                                        }

                                        // Slack-style nested subagent chain under the active Depth-0 Session Orchestrator.
                                        let mut sa_inputs: Vec<SubagentInput> = snap
                                            .subagents
                                            .iter()
                                            .map(|r| SubagentInput {
                                                id: r.id.clone(),
                                                session_id: r.session_id.clone(),
                                                parent_id: r.parent_id.clone(),
                                                agent: r.agent.clone(),
                                                kind: r.kind.clone(),
                                                status: r.status.clone(),
                                                steps: r.steps,
                                                duration_ms: r.duration_ms,
                                                read_only: r.read_only,
                                                depth: r.depth,
                                                prompt: r.prompt.clone(),
                                                result: r.result.clone(),
                                            })
                                            .collect();
                                        if let Some(live_map) = self.live_registry.session_map(&snap.session_id) {
                                            let known: HashSet<String> = sa_inputs.iter().map(|r| r.id.clone()).collect();
                                            for (lid, entry) in live_map {
                                                if !known.contains(lid) {
                                                    if let Some(nested) = parse_nested_subagent_preview(lid, &entry.preview) {
                                                        sa_inputs.push(nested);
                                                    }
                                                    sa_inputs.push(SubagentInput {
                                                        id: lid.clone(),
                                                        session_id: String::new(),
                                                        parent_id: String::new(),
                                                        agent: entry.agent.clone(),
                                                        kind: "live".into(),
                                                        status: entry.status.clone(),
                                                        steps: entry.steps,
                                                        duration_ms: 0,
                                                        read_only: false,
                                                        depth: 1,
                                                        prompt: entry.preview.clone(),
                                                        result: entry.preview.clone(),
                                                    });
                                                }
                                            }
                                        }
                                        if !sa_inputs.is_empty() {
                                            let updated_ts = self.apps.get(&snap.session_id).map(|a| a.session.updated_at).unwrap_or(0);
                                            let tree_nodes: Vec<SubagentNode> = if !running {
                                                if let Some(cached) = self.tree_cache.get_if_fresh(&snap.session_id, updated_ts) {
                                                    cached.to_vec()
                                                } else {
                                                    let built = build_subagent_tree(&sa_inputs);
                                                    self.tree_cache.insert(snap.session_id.clone(), updated_ts, built.clone());
                                                    built
                                                }
                                            } else {
                                                build_subagent_tree(&sa_inputs)
                                            };
                                            ui.add_space(4.0);
                                            let active_rt_ref = self.reply_target.as_ref();
                                            let root_chain = vec!["Orchestrator".to_string()];
                                            draw_subagent_nodes(
                                                ui,
                                                &mut self.icons,
                                                &p,
                                                &tree_nodes,
                                                &active_tid,
                                                &snap.session_id,
                                                &root_chain,
                                                viewport_w,
                                                &mut self.collapsed_subagents,
                                                active_rt_ref,
                                                &mut actions,
                                            );
                                            ui.add_space(6.0);
                                        }

                                        // Optimistic inline reply cards awaiting worker completion.
                                        for opt in self.optimistic_replies.iter().filter(|r| r.session_id == snap.session_id) {
                                            ui.horizontal_top(|ui| {
                                                ui.add_space(16.0);
                                                let card_max_w = (col_w - 16.0).max(80.0);
                                                Frame::default()
                                                    .fill(p.card)
                                                    .stroke(Stroke::new(1.0_f32, p.accent))
                                                    .corner_radius(CornerRadius::same(8))
                                                    .inner_margin(Margin { left: 10, right: 10, top: 6, bottom: 6 })
                                                    .show(ui, |ui| {
                                                        ui.vertical(|ui| {
                                                            ui.set_max_width((card_max_w - 20.0).max(60.0));
                                                            ui.add(egui::Label::new(RichText::new(format!("Sending to {}…", opt.role_label)).font(med(11.5)).color(p.accent)).wrap());
                                                            ui.add(egui::Label::new(RichText::new(&opt.prompt).font(prop(13.0)).color(p.text)).wrap());
                                                        });
                                                    });
                                            });
                                            ui.add_space(4.0);
                                        }

                                        if running {
                                            ui.add_space(6.0);
                                            ui.horizontal(|ui| {
                                                ring_spinner(ui, &p);
                                                let elapsed = self.runs.get(&self.active).map(|r| r.started.elapsed().as_secs()).unwrap_or(0);
                                                let qn = self.queued_by.get(&self.active).map(Vec::len).unwrap_or(0);
                                                let q = if qn == 0 { String::new() } else { format!(" · {} queued", qn) };
                                                let label = format!("{} · {}:{:02}{}", first_chars(&self.status, 64), elapsed / 60, elapsed % 60, q);
                                                ui.label(RichText::new(label).font(prop(13.0)).color(p.text_base));
                                            });
                                        }
                                    });
                                });
                                ui.add_space(16.0);
                                if jump_now {
                                    let bottom = ui.next_widget_position();
                                    ui.scroll_to_rect(Rect::from_min_size(bottom, Vec2::new(1.0, 32.0)), Some(Align::BOTTOM));
                                }
                            });

                        if jump_now {
                            self.jump_to_latest = false;
                        }
                        let at_end = scroll_out.state.offset.y + scroll_out.inner_rect.height() >= scroll_out.content_size.y - 24.0;
                        self.follow = at_end || jump_now;
                        if copy_error {
                            if let Some(text) = self.error_state.error.clone() {
                                ui.ctx().copy_text(text);
                            }
                        }
                        if clear_error {
                            self.error_state.dismiss();
                        }
                        if let Some(prompt) = retry_prompt {
                            self.error_state.clear_on_start();
                            self.start_worker_retry(prompt);
                        }
                    });
            });

        if toggle_right {
            if narrow {
                self.narrow_right_open = !self.narrow_right_open;
            } else {
                self.right_open = !self.right_open;
            }
        }

        if self.show_diagram {
            let mut open = self.show_diagram;
            egui::Window::new("moore_diagram")
                .title_bar(false)
                .open(&mut open)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .default_size([720.0, 580.0]).max_size(ctx.screen_rect().size() - Vec2::new(32.0, 96.0)).resizable(true)
                .frame(
                    Frame::default()
                        .fill(p.panel)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::same(16)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Moore Automaton").font(prop(16.0)).color(p.text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(ui, &mut self.icons, &p, "close", 14.0, p.icon, 26.0).clicked() {
                                self.show_diagram = false;
                            }
                        });
                    });
                    if let Some(snap) = self.snapshot.as_ref() {
                        ui.label(RichText::new(format!("state {} / {} · {} · {}", snap.moore_state, snap.moore_output, plural(snap.moore_events as usize, "event"), plural(snap.moore_snapshots, "snapshot"))).font(mono(11.5)).color(p.text_weak));
                        ui.add_space(6.0);
                        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                            ui.label(RichText::new("Mermaid").font(prop(12.0)).color(p.text_weak));
                            code_block(ui, &p, &mut self.icons, &snap.moore_mermaid, "");
                            ui.label(RichText::new("Graphviz DOT").font(prop(12.0)).color(p.text_weak));
                            code_block(ui, &p, &mut self.icons, &snap.moore_dot, "");
                        });
                    }
                });
            self.show_diagram = open;
        }

        if self.show_help {
            let (tool_count, plugin_count) = self.snapshot.as_ref().map(|s| (s.enabled_tools, s.plugins.iter().filter(|x| x.kind == PluginKind::Plugin).count())).unwrap_or((0, 0));
            let mut open = self.show_help;
            let mut close_help = false;
            egui::Window::new("help_window")
                .title_bar(false)
                .open(&mut open)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .default_size([680.0, 560.0]).max_size(ctx.screen_rect().size() - Vec2::new(32.0, 96.0)).resizable(true)
                .frame(
                    Frame::default()
                        .fill(p.panel)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::same(16)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Commands").font(prop(16.0)).color(p.text));
                        ui.label(RichText::new(format!("{} slash commands · {} tools · {} plugins", slash::COMMANDS.len(), tool_count, plugin_count)).font(prop(12.0)).color(p.text_weak));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(ui, &mut self.icons, &p, "close", 14.0, p.icon, 26.0).clicked() {
                                close_help = true;
                            }
                        });
                    });
                    ui.add_space(6.0);
                    weak_separator(ui, &p);
                    ui.add_space(6.0);
                    ui.label(RichText::new("Enter sends · Shift+Enter newline · Esc stops or clears · Ctrl+K search · Ctrl+N new thread · Ctrl+W close tab · Ctrl+Tab cycle").font(prop(12.0)).color(p.text_base));
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        let mut picked_cmd: Option<String> = None;
                        for c in slash::COMMANDS {
                            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
                            let painter = ui.painter().clone();
                            if resp.hovered() {
                                painter.rect_filled(rect, CornerRadius::same(6), p.card);
                            }
                            let name = format!("/{}", c.name);
                            let name_g = painter.layout_no_wrap(name, mono(12.5), p.text);
                            let name_w = name_g.size().x;
                            painter.galley(Pos2::new(rect.left() + 6.0, rect.center().y - name_g.size().y * 0.5), name_g, p.text);
                            let args_x = rect.left() + 6.0 + name_w + 8.0;
                            let args_max = (rect.width() * 0.28).max(40.0);
                            let args_g = ellipsize(&painter, c.args, prop(12.0), p.text_weak, args_max);
                            let args_w = if c.args.is_empty() { 0.0 } else { args_g.size().x + 12.0 };
                            if !c.args.is_empty() {
                                painter.galley(Pos2::new(args_x, rect.center().y - args_g.size().y * 0.5), args_g, p.text_weak);
                            }
                            let sum_x = args_x + args_w;
                            let sum_max = (rect.right() - 6.0 - sum_x).max(40.0);
                            let sum_g = ellipsize(&painter, c.summary, prop(12.0), p.text_base, sum_max);
                            painter.galley(Pos2::new(rect.right() - 6.0 - sum_g.size().x, rect.center().y - sum_g.size().y * 0.5), sum_g, p.text_base);
                            if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(c.summary).clicked() {
                                picked_cmd = Some(format!("/{} ", c.name));
                            }
                        }
                        if let Some(cmd) = picked_cmd {
                            actions.push(UiAction::SetInput(cmd));
                            close_help = true;
                        }
                    });
                });
            self.show_help = open && !close_help;
        }

        self.draw_toast(ctx, &p);
        if self.menu_open {
            draw_app_menu(ctx, self, &p, &mut actions);
        }
        if self.session_menu_open {
            draw_session_menu(ctx, self, &p, &mut actions);
        }
        if self.overflow_menu_open {
            draw_thread_overflow_menu(ctx, self, &p, &mut actions);
        }
        if self.tab_context_open.is_some() {
            draw_tab_context_menu(ctx, self, &p, &mut actions);
        }
        if self.search_open {
            draw_search_modal(ctx, self, &p, &mut actions);
        }

        if self.agent_menu_open {
            if let Some(snap) = self.snapshot.as_ref() {
                let mut ordered_agents: Vec<(String, String, String, String, bool)> = Vec::new();
                for kind_key in ["agent", "category"] {
                    for a in snap.agents.iter().filter(|a| a.kind == kind_key) {
                        ordered_agents.push((a.id.clone(), a.name.clone(), a.kind.clone(), a.reasoning.clone(), a.read_only));
                    }
                }
                let n = ordered_agents.len();
                if n > 0 && self.agent_menu_index >= n {
                    self.agent_menu_index = 0;
                }
                let mut close = false;
                if n > 0 {
                    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
                        self.agent_menu_index = (self.agent_menu_index + 1) % n;
                    }
                    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
                        self.agent_menu_index = (self.agent_menu_index + n - 1) % n;
                    }
                    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                        if let Some((id, ..)) = ordered_agents.get(self.agent_menu_index) {
                            actions.push(UiAction::Slash(format!("/agent {id}")));
                        }
                        close = true;
                    }
                }
                let screen = ctx.screen_rect();
                egui::Area::new(egui::Id::new("agent_menu_backdrop"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(Pos2::ZERO)
                    .show(ctx, |ui| {
                        let (_, r) = ui.allocate_exact_size(screen.size(), Sense::click());
                        if r.clicked() || r.secondary_clicked() {
                            close = true;
                        }
                    });
                let current = snap.active_agent.clone();
                let pop_w = (screen.width() - 24.0).clamp(220.0, 312.0);
                let pop_h = 396.0_f32.min((screen.height() - 24.0).max(160.0));
                let (ax, ay) = clamp_popover(
                    (self.agent_menu_anchor.x, self.agent_menu_anchor.y - pop_h),
                    (pop_w, pop_h),
                    (screen.width(), screen.height()),
                    8.0,
                );
                let selected_idx = self.agent_menu_index;
                let mut new_idx: Option<usize> = None;
                egui::Area::new(egui::Id::new("agent_menu"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(Pos2::new(ax, ay))
                    .show(ctx, |ui| {
                        Frame::default()
                            .fill(p.panel)
                            .stroke(Stroke::new(1.0_f32, p.border_weak))
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::same(6))
                            .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: p.shadow })
                            .show(ui, |ui| {
                                ui.set_width(pop_w - 12.0);
                                egui::ScrollArea::vertical().id_salt("agent_menu_scroll").max_height(pop_h - 16.0).show(ui, |ui| {
                                    let mut flat_idx = 0usize;
                                    for (kind_title, kind_key) in [("Agents", "agent"), ("Categories (task tool)", "category")] {
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            ui.add_space(6.0);
                                            ui.label(RichText::new(kind_title).font(prop(11.5)).color(p.text_weak));
                                        });
                                        for (id, name, _kind, reasoning, read_only) in ordered_agents.iter().filter(|x| x.2 == kind_key) {
                                            let cur_idx = flat_idx;
                                            flat_idx += 1;
                                            let selected = *id == current;
                                            let kb_sel = cur_idx == selected_idx;
                                            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
                                            if kb_sel || resp.hovered() {
                                                ui.painter().rect_filled(rect, CornerRadius::same(7), p.card);
                                            }
                                            if resp.hovered() {
                                                new_idx = Some(cur_idx);
                                            }
                                            let painter = ui.painter().clone();
                                            if selected {
                                                painter.text(Pos2::new(rect.left() + 8.0, rect.center().y), Align2::LEFT_CENTER, "✓", prop(13.0), p.text);
                                            }
                                            let meta = format!("{}{}", reasoning, if *read_only { " · ro" } else { "" });
                                            let meta_g = painter.layout_no_wrap(meta, mono(10.5), p.text_weak);
                                            let meta_w = meta_g.size().x;
                                            let label = name.split(" - ").next().unwrap_or(name);
                                            let lbl_max = (rect.width() - 32.0 - meta_w - 8.0).max(40.0);
                                            let lbl_g = ellipsize(&painter, label, if selected { med(13.0) } else { prop(13.0) }, p.text, lbl_max);
                                            painter.galley(Pos2::new(rect.left() + 24.0, rect.center().y - lbl_g.size().y * 0.5), lbl_g, p.text);
                                            painter.galley(Pos2::new(rect.right() - 8.0 - meta_w, rect.center().y - meta_g.size().y * 0.5), meta_g, p.text_weak);
                                            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                                actions.push(UiAction::Slash(format!("/agent {id}")));
                                                close = true;
                                            }
                                        }
                                    }
                                });
                            });
                    });
                if let Some(i) = new_idx {
                    self.agent_menu_index = i;
                }
                if close {
                    self.agent_menu_open = false;
                    self.agent_menu_index = 0;
                }
            }
        }
        if self.connect_open {
            let providers = omo_core::config::PROVIDERS;
            let sel = self.connect_provider.min(providers.len().saturating_sub(1));
            let screen = ctx.screen_rect();
            let (mx, my, mw, mh) = modal_bounds((screen.width(), screen.height()), 460.0, 390.0, 12.0);
            let mut do_connect = false;
            let mut do_close = false;
            egui::Area::new(egui::Id::new("connect_backdrop"))
                .order(egui::Order::Foreground)
                .fixed_pos(Pos2::ZERO)
                .show(ctx, |ui| {
                    let (rect, r) = ui.allocate_exact_size(screen.size(), Sense::click());
                    ui.painter().rect_filled(rect, CornerRadius::same(0), modal_scrim(&p));
                    if r.clicked() || r.secondary_clicked() {
                        do_close = true;
                    }
                });
            egui::Area::new(egui::Id::new("connect_modal"))
                .order(egui::Order::Foreground)
                .fixed_pos(Pos2::new(mx, my))
                .show(ctx, |ui| {
                    Frame::default()
                        .fill(p.panel)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::same(18))
                        .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: p.shadow })
                        .show(ui, |ui| {
                            ui.set_width((mw - 36.0).max(200.0));
                            ui.set_max_height((mh - 36.0).max(160.0));
                            egui::ScrollArea::vertical().id_salt("connect_modal_scroll").auto_shrink([false, true]).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Connect a provider").font(med(16.0)).color(p.text));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if custom_button(ui, &p, "Close", false, true).clicked() {
                                            do_close = true;
                                        }
                                    });
                                });
                                ui.add_space(4.0);
                                ui.label(RichText::new("OpenCode desktop style — pick a provider, paste its API key, connect. Keys are stored locally in ~/.omo/agent/auth.json.").font(prop(12.5)).color(p.text_base));
                                ui.add_space(10.0);
                                for (idx, pr) in providers.iter().enumerate() {
                                    let selected = sel == idx;
                                    let connected = omo_core::config::resolve_provider_key(pr.id).is_some();
                                    let label = format!("{}  {}{}", if selected { "●" } else { "○" }, pr.name, if connected { "  (connected)" } else { "" });
                                    if custom_button(ui, &p, &label, selected, true).on_hover_text(pr.note).clicked() {
                                        self.connect_provider = idx;
                                        self.connect_key.clear();
                                        self.connect_status = None;
                                        self.focus_connect_key = true;
                                    }
                                    ui.add_space(2.0);
                                }
                                ui.add_space(8.0);
                                let info = &providers[sel];
                                ui.label(RichText::new(format!("{} API key — {}", info.name, info.note)).font(prop(12.5)).color(p.text_base));
                                ui.add_space(4.0);
                                let key_edit = ui.add(
                                    egui::TextEdit::singleline(&mut self.connect_key)
                                        .id(egui::Id::new("connect_key_input"))
                                        .password(true)
                                        .hint_text(RichText::new(format!("Paste {} key…", info.name)).color(p.text_weak))
                                        .desired_width(f32::INFINITY)
                                        .font(mono(12.5)),
                                );
                                if self.focus_connect_key {
                                    key_edit.request_focus();
                                    self.focus_connect_key = false;
                                }
                                let key_enter = key_edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                ui.add_space(4.0);
                                ui.label(RichText::new(format!("env fallback: {} · endpoint: {}", info.env, info.base_url)).font(mono(10.5)).color(p.text_weaker));
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    let can = !self.connect_key.trim().is_empty();
                                    if custom_button(ui, &p, &format!("Connect {}", info.name), true, can).clicked() || (key_enter && can) {
                                        do_connect = true;
                                    }
                                    if custom_button(ui, &p, "Disconnect", false, omo_core::config::resolve_provider_key(info.id).is_some()).clicked() {
                                        let res = omo_core::config::remove_provider_key(info.id);
                                        self.connect_status = Some(match res {
                                            Ok(m) => m,
                                            Err(e) => e,
                                        });
                                    }
                                });
                                if let Some(st) = &self.connect_status {
                                    ui.add_space(8.0);
                                    ui.add(egui::Label::new(RichText::new(redact_sensitive_preview(st)).font(prop(12.5)).color(p.text_base)).selectable(true));
                                }
                            });
                        });
                });
            if do_connect {
                let info = &providers[sel];
                let key = self.connect_key.clone();
                match omo_core::config::save_provider_key(info.id, &key) {
                    Ok(msg) => {
                        self.connect_status = Some(msg.clone());
                        self.connect_key.clear();
                        if let Some(app) = self.apps.get_mut(&self.active) {
                            app.session.meta.insert("connected_provider".into(), info.id.to_string());
                            if info.id != "openrouter" {
                                app.session.meta.insert("provider".into(), info.id.to_string());
                            }
                            let _ = app.save();
                        }
                        self.refresh();
                        self.events.push(format!("connect: {msg}"));
                        omo_core::logging::info("connect", format!("provider {} connected from desktop modal", info.id));
                        self.push_toast(format!("{} connected.", info.name));
                    }
                    Err(e) => self.connect_status = Some(e),
                }
            }
            if do_close {
                self.connect_open = false;
            }
        }

        if let Some((label, act)) = self.pending_confirm.clone() {
            let screen = ctx.screen_rect();
            let mut yes = confirm_enter;
            let mut no = false;
            egui::Area::new(egui::Id::new("confirm_backdrop"))
                .order(egui::Order::Foreground)
                .fixed_pos(Pos2::ZERO)
                .show(ctx, |ui| {
                    let (rect, r) = ui.allocate_exact_size(screen.size(), Sense::click());
                    ui.painter().rect_filled(rect, CornerRadius::same(0), modal_scrim(&p));
                    if r.clicked() || r.secondary_clicked() {
                        no = true;
                    }
                });
            let (mx, my, mw, _mh) = modal_bounds((screen.width(), screen.height()), 380.0, 150.0, 12.0);
            egui::Area::new(egui::Id::new("confirm_modal"))
                .order(egui::Order::Foreground)
                .fixed_pos(Pos2::new(mx, my))
                .show(ctx, |ui| {
                    Frame::default()
                        .fill(p.panel)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::same(16))
                        .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: p.shadow })
                        .show(ui, |ui| {
                            ui.set_width((mw - 32.0).max(200.0));
                            ui.label(RichText::new(&label).font(med(15.0)).color(p.text));
                            ui.add_space(6.0);
                            let body = if matches!(&act, UiAction::Slash(_)) {
                                "This removes the conversation messages from this session. This cannot be undone."
                            } else {
                                "This closes the app. Running work will stop."
                            };
                            ui.label(RichText::new(body).font(prop(13.0)).color(p.text_base));
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                let ok_label = if matches!(&act, UiAction::Slash(_)) { "Clear transcript" } else { "Quit" };
                                if custom_button(ui, &p, ok_label, true, true).clicked() {
                                    yes = true;
                                }
                                let cancel_resp = custom_button(ui, &p, "Cancel", false, true);
                                ctx.data_mut(|d| d.insert_temp(cancel_key, cancel_resp.id));
                                if cancel_resp.clicked()
                                    || (cancel_resp.has_focus()
                                        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)))
                                {
                                    no = true;
                                }
                            });
                        });
                });
            if no {
                self.pending_confirm = None;
            } else if yes {
                self.pending_confirm = None;
                actions.push(act);
            }
        }

        for action in actions {
            match action {
                UiAction::Slash(cmd) => self.exec_slash(&cmd),
                UiAction::NewThread => self.new_thread(None),
                UiAction::SelectThread(tid) => self.select_thread(&tid),
                UiAction::CloseThread(tid) => self.close_thread_tab(&tid),
                UiAction::TogglePinThread(tid) => {
                    self.workspace_threads.toggle_pin(&tid, omo_core::util::now_unix());
                    let _ = save_workspace_threads_atomic(&self.tabs_path, &self.workspace_threads);
                }
                UiAction::FocusSession(sid) => {
                    self.expanded_sessions.insert(sid.clone());
                    self.switch_session(&sid);
                }
                UiAction::SetReply(rt) => {
                    self.reply_target = Some(rt);
                    self.focus_composer = true;
                }
                UiAction::ClearReply => {
                    self.reply_target = None;
                    self.focus_composer = true;
                }
                UiAction::Prompt(prompt) => {
                    let active_tid = self.workspace_threads.active_thread_id.clone();
                    let active_sid = self.active.clone();
                    let blank = self.thread_is_blank_only(&active_tid);
                    let rt_opt = self.reply_target.clone();
                    let target_sid = rt_opt.as_ref().map(|r| r.session_id.as_str()).unwrap_or(active_sid.as_str());
                    let target_running = self.runs.contains_key(target_sid);
                    let child_sid: Option<String> = rt_opt.as_ref().and_then(|r| {
                        let sa_id = r.subagent_id.as_deref()?;
                        self.apps
                            .get(&r.session_id)?
                            .subagents
                            .iter()
                            .find(|sa| sa.id == sa_id)
                            .map(|sa| sa.session_id.clone())
                    });
                    let is_primary = rt_opt
                        .as_ref()
                        .and_then(|r| {
                            self.snapshot
                                .as_ref()?
                                .agents
                                .iter()
                                .find(|a| a.id == r.role_label)
                                .map(|a| a.kind == "agent" && a.id == "sisyphus")
                        })
                        .unwrap_or(false);
                    let route = resolve_composer_route(
                        &prompt,
                        &active_tid,
                        &active_sid,
                        blank,
                        rt_opt.as_ref(),
                        target_running,
                        child_sid.as_deref(),
                        is_primary,
                    );
                    let queued_follow_up = queued_follow_up_for_route(&route);
                    match route {
                        ComposerRoute::Noop => {}
                        ComposerRoute::RunSlash { session_id, cmd } => {
                            self.exec_slash_for(&session_id, &cmd)
                        }
                        ComposerRoute::RunInCurrentBlank { session_id, prompt } => {
                            self.workspace_threads.rename_if_default(&active_tid, &prompt, omo_core::util::now_unix());
                            let _ = save_workspace_threads_atomic(&self.tabs_path, &self.workspace_threads);
                            self.spawn_job(session_id, WorkerJob::Turn { prompt, retry: false });
                        }
                        ComposerRoute::SpawnNewDepth0Session { thread_id, prompt } => {
                            let harness = self
                                .apps
                                .get(&active_sid)
                                .map(|a| load_session_thread_meta(&a.session.meta).harness)
                                .unwrap_or(HarnessKind::Moore);
                            self.spawn_new_depth0_session(thread_id, prompt, harness);
                        }
                        ComposerRoute::ReplyToSession { session_id, prompt, queue } => {
                            self.optimistic_replies.push(OptimisticReply {
                                id: omo_core::util::unique_id("opt"),
                                session_id: session_id.clone(),
                                subagent_id: None,
                                role_label: "Orchestrator".into(),
                                prompt: prompt.clone(),
                                created_at: omo_core::util::now_unix(),
                            });
                            if queue {
                                if let Some(item) = queued_follow_up.clone() {
                                    self.queue_follow_up(&session_id, item);
                                }
                            } else {
                                self.spawn_job(session_id, WorkerJob::Turn { prompt, retry: false });
                            }
                        }
                        ComposerRoute::ReplyToSubagent { root_session_id, child_session_id, agent, prompt, queue } => {
                            self.optimistic_replies.push(OptimisticReply {
                                id: omo_core::util::unique_id("opt"),
                                session_id: root_session_id.clone(),
                                subagent_id: rt_opt.as_ref().and_then(|r| r.subagent_id.clone()),
                                role_label: agent.clone(),
                                prompt: prompt.clone(),
                                created_at: omo_core::util::now_unix(),
                            });
                            if queue {
                                if let Some(item) = queued_follow_up.clone() {
                                    self.queue_follow_up(&root_session_id, item);
                                }
                            } else {
                                self.spawn_job(
                                    root_session_id,
                                    WorkerJob::SubagentFollowUp {
                                        child_session_id,
                                        agent,
                                        prompt,
                                    },
                                );
                            }
                        }
                        ComposerRoute::ReplyViaRootHandoff { root_session_id, chain_path, prompt, queue } => {
                            let handoff = format_handoff_prompt(&chain_path, &prompt);
                            self.optimistic_replies.push(OptimisticReply {
                                id: omo_core::util::unique_id("opt"),
                                session_id: root_session_id.clone(),
                                subagent_id: rt_opt.as_ref().and_then(|r| r.subagent_id.clone()),
                                role_label: chain_path.last().cloned().unwrap_or_else(|| "Orchestrator".into()),
                                prompt: prompt.clone(),
                                created_at: omo_core::util::now_unix(),
                            });
                            if queue {
                                if let Some(item) = queued_follow_up.clone() {
                                    self.queue_follow_up(&root_session_id, item);
                                }
                            } else {
                                self.spawn_job(root_session_id, WorkerJob::Turn { prompt: handoff, retry: false });
                            }
                        }
                    }
                }
                UiAction::SetInput(text) => {
                    self.input = text;
                    self.focus_composer = true;
                }
                UiAction::Stop => self.request_stop(),
                UiAction::DispatchNextQueued => {
                    let active_id = self.active.clone();
                    self.dispatch_next_queued(&active_id);
                }
                UiAction::JumpLatest => {
                    self.follow = true;
                    self.jump_to_latest = true;
                    ctx.request_repaint();
                }
                UiAction::ConfirmClear => {
                    self.pending_confirm = Some(("Clear transcript".to_string(), UiAction::Slash("/clear".into())));
                }
                UiAction::ConfirmQuit => {
                    self.pending_confirm = Some(("Quit Oh My OpenCode".to_string(), UiAction::Close));
                }
                UiAction::OpenSearch => {
                    self.search_open = true;
                    self.search_index = 0;
                    self.focus_search = true;
                    self.menu_open = false;
                    self.session_menu_open = false;
                    self.overflow_menu_open = false;
                }
                UiAction::ShowHelp(v) => self.show_help = v,
                UiAction::Close => {
                    self.allow_close = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                UiAction::ToggleRight => {
                    if !ViewportClass::from_width(ctx.screen_rect().width()).docks_right_panel() {
                        self.narrow_right_open = !self.narrow_right_open;
                    } else {
                        self.right_open = !self.right_open;
                    }
                }
                UiAction::Theme(t) => {
                    let t = t.to_ascii_lowercase();
                    if let Some(s) = self.snapshot.as_mut() {
                        s.theme = t.clone();
                    }
                    if let Some(app) = self.apps.get_mut(&self.active) {
                        app.theme = t.clone();
                        app.session.meta.insert("theme".into(), t.clone());
                        let _ = app.save();
                        self.refresh();
                    } else {
                        self.theme_override = Some(t.clone());
                    }
                    self.push_toast(format!("Theme set to {t}."));
                }
            }
        }
    }
}

fn main() {
    omo_core::logging::init();
    let cwd = workspace_arg();
    omo_core::logging::info("desktop", format!("launch {APP_NAME} {APP_VERSION} cwd={}", cwd.display()));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_decorations(false)
            .with_maximized(true)
            .with_inner_size([1060.0, 680.0])
            .with_min_inner_size([390.0, 470.0])
            .with_title(APP_NAME),
        ..Default::default()
    };
    let app_cwd = cwd.clone();
    let run = eframe::run_native(
        "Oh My OpenCode",
        options,
        Box::new(move |cc| Ok(Box::new(OmoDesktopApp::new(app_cwd, &cc.egui_ctx)))),
    );
    if let Err(e) = run {
        eprintln!("failed to launch {APP_NAME} desktop: {e}");
        eprintln!("Workspace: {}", cwd.display());
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omo_core::session::{Session, SessionStore};
    use std::ffi::OsString;
    use std::path::Path;
    use std::sync::{Mutex, MutexGuard};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct TestEnv {
        _lock: MutexGuard<'static, ()>,
        dir: PathBuf,
        workspace: PathBuf,
        code_home: PathBuf,
        prev_home: Option<OsString>,
        prev_code: Option<OsString>,
        prev_plugins: Option<OsString>,
        prev_workspace: Option<OsString>,
    }

    impl TestEnv {
        fn new(tag: &str) -> Self {
            let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let dir = std::env::temp_dir().join(format!(
                "omo-desktop-app-test-{}-{}-{}",
                std::process::id(),
                tag,
                omo_core::util::unique_id("tmp")
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let workspace = dir.join("workspace");
            let code_home = dir.join("omo-code-home");
            std::fs::create_dir_all(&workspace).unwrap();
            std::fs::create_dir_all(&code_home).unwrap();
            let prev_home = std::env::var_os("OMO_HOME");
            let prev_code = std::env::var_os("OMO_CODE_HOME");
            let prev_plugins = std::env::var_os("OMO_PLUGINS_DIR");
            let prev_workspace = std::env::var_os("OMO_WORKSPACE");
            std::env::set_var("OMO_HOME", dir.join("omo-home"));
            std::env::set_var("OMO_CODE_HOME", &code_home);
            std::env::set_var("OMO_PLUGINS_DIR", dir.join("plugins"));
            std::env::set_var("OMO_WORKSPACE", &workspace);
            Self {
                _lock: lock,
                dir,
                workspace,
                code_home,
                prev_home,
                prev_code,
                prev_plugins,
                prev_workspace,
            }
        }

        fn store(&self) -> SessionStore {
            let store = SessionStore::new(self.code_home.join("sessions"));
            std::fs::create_dir_all(&store.dir).unwrap();
            store
        }

        fn tabs_path(&self) -> PathBuf {
            let omo_home = self.dir.join("omo-home");
            omo_desktop::tabs::tabs_file_path(&omo_home, &self.workspace.display().to_string())
        }
    }

    impl Drop for TestEnv {
        fn drop(&mut self) {
            match &self.prev_home {
                Some(v) => std::env::set_var("OMO_HOME", v),
                None => std::env::remove_var("OMO_HOME"),
            }
            match &self.prev_code {
                Some(v) => std::env::set_var("OMO_CODE_HOME", v),
                None => std::env::remove_var("OMO_CODE_HOME"),
            }
            match &self.prev_plugins {
                Some(v) => std::env::set_var("OMO_PLUGINS_DIR", v),
                None => std::env::remove_var("OMO_PLUGINS_DIR"),
            }
            match &self.prev_workspace {
                Some(v) => std::env::set_var("OMO_WORKSPACE", v),
                None => std::env::remove_var("OMO_WORKSPACE"),
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn write_root_session(
        store: &SessionStore,
        cwd: &Path,
        id: &str,
        title: &str,
        thread_id: &str,
        root_order: u64,
        updated_at: u64,
        message_pairs: usize,
    ) {
        let mut sess = Session::new(cwd);
        sess.id = id.to_string();
        sess.title = title.to_string();
        sess.cwd = cwd.display().to_string();
        sess.created_at = updated_at;
        sess.updated_at = updated_at;
        for i in 0..message_pairs {
            sess.messages.push(ChatMessage::user(format!("user message {i}")));
            sess.messages
                .push(ChatMessage::assistant(format!("assistant reply {i}"), Vec::new()));
        }
        save_session_thread_meta(&mut sess.meta, thread_id, "thread", root_order, HarnessKind::Moore);
        store.save(&sess).unwrap();
    }

    fn thread_meta(
        id: &str,
        title: &str,
        open: bool,
        pinned: bool,
        projects: &[&str],
        now: u64,
    ) -> omo_desktop::tabs::ThreadMeta {
        let mut meta = omo_desktop::tabs::ThreadMeta::new(id, title, now);
        meta.open = open;
        meta.pinned = pinned;
        meta.linked_projects = projects.iter().map(|s| s.to_string()).collect();
        meta
    }

    #[test]
    fn restart_rehydrates_persisted_thread_sessions_and_ctrl_k() {
        let env = TestEnv::new("rehydrate");
        let store = env.store();
        write_root_session(&store, &env.workspace, "s_a1", "Alpha one", "thr_a", 2, 100, 1);
        write_root_session(&store, &env.workspace, "s_a2", "Alpha two", "thr_a", 5, 200, 2);
        write_root_session(&store, &env.workspace, "s_b1", "Beta one", "thr_b", 3, 300, 1);
        write_root_session(&store, &env.workspace, "s_d1", "Delta one", "thr_d", 1, 60, 1);

        let ws = WorkspaceThreads {
            threads: vec![
                thread_meta("thr_a", "Alpha Thread", true, false, &["proj-a"], 1),
                thread_meta("thr_b", "Beta Thread", true, false, &["proj-b"], 2),
                thread_meta("thr_d", "Delta Thread", false, false, &[], 3),
            ],
            active_thread_id: "thr_a".to_string(),
        };
        save_workspace_threads_atomic(&env.tabs_path(), &ws).unwrap();

        let ctx = egui::Context::default();
        let mut app = OmoDesktopApp::new(env.workspace.clone(), &ctx);

        assert_eq!(app.workspace_threads.active_thread_id, "thr_a");
        assert_eq!(app.active, "s_a2", "must reconcile away from the latest root in another thread");
        assert_eq!(app.thread_sessions("thr_a"), vec!["s_a1".to_string(), "s_a2".to_string()]);
        assert_eq!(app.thread_sessions("thr_b"), vec!["s_b1".to_string()]);
        assert_eq!(app.thread_sessions("thr_d"), vec!["s_d1".to_string()]);
        assert_eq!(app.apps.get("s_a2").unwrap().session.messages.len(), 4);
        assert!(!app.thread_is_blank_only("thr_d"), "persisted non-empty session is not blank-only");

        // root_order_seq seeded from max persisted root order (5) -> next is 6.
        assert!(app.root_order_seq >= 5);
        assert_eq!(app.next_root_order(), 6);

        // Ctrl+K session items include persisted sessions that were never loaded in memory.
        let items = app.search_session_items();
        let a1 = items
            .iter()
            .find(|i| i.id == "s_a1")
            .expect("persisted session s_a1 must appear in Ctrl+K search items");
        assert_eq!(a1.thread_id, "thr_a");
        assert_eq!(a1.thread_title, "Alpha Thread");
        assert_eq!(a1.title, "Alpha one");
        assert!(items.iter().any(|i| i.id == "s_b1"));
        let hits = search_workspace(
            "Alpha one",
            &app.workspace_threads.threads,
            &items,
            &[],
        );
        assert!(hits.iter().any(|h| matches!(h, SearchHit::Session { session_id, .. } if session_id == "s_a1")));

        // select_thread loads the latest persisted session via SessionPick::Id.
        app.select_thread("thr_b");
        assert_eq!(app.workspace_threads.active_thread_id, "thr_b");
        assert_eq!(app.active, "s_b1");
        assert_eq!(app.apps.get("s_b1").unwrap().session.messages.len(), 2);
        app.select_thread("thr_a");
        assert_eq!(app.workspace_threads.active_thread_id, "thr_a");
        assert_eq!(app.active, "s_a2");
        assert_eq!(app.apps.get("s_a2").unwrap().session.messages.len(), 4);
    }

    #[test]
    fn restart_preserves_saved_tab_open_active_pinned_state() {
        let env = TestEnv::new("tabstate");
        let store = env.store();
        write_root_session(&store, &env.workspace, "s_active", "Active session", "t_active", 2, 100, 1);
        write_root_session(&store, &env.workspace, "s_closed", "Closed latest session", "t_closed", 1, 900, 1);
        write_root_session(&store, &env.workspace, "s_pinned", "Pinned session", "t_pinned", 3, 50, 0);
        write_root_session(&store, &env.workspace, "s_new", "Derived closed title", "t_new", 4, 950, 1);

        let ws = WorkspaceThreads {
            threads: vec![
                thread_meta("t_pinned", "Pinned Thread", true, true, &[], 1),
                thread_meta("t_active", "Active Thread", true, false, &["proj-a"], 2),
                thread_meta("t_closed", "Closed Thread", false, false, &["proj-b"], 3),
                thread_meta("t_new", "New thread", false, false, &[], 4),
            ],
            active_thread_id: "t_active".to_string(),
        };
        save_workspace_threads_atomic(&env.tabs_path(), &ws).unwrap();

        let ctx = egui::Context::default();
        let app = OmoDesktopApp::new(env.workspace.clone(), &ctx);

        let ids: Vec<&str> = app.workspace_threads.threads.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["t_pinned", "t_active", "t_closed", "t_new"], "saved order preserved");
        let active = app.workspace_threads.get("t_active").unwrap();
        assert!(active.open);
        assert_eq!(active.title, "Active Thread");
        assert_eq!(active.linked_projects, vec!["proj-a".to_string()]);
        let closed = app.workspace_threads.get("t_closed").unwrap();
        assert!(!closed.open, "closed thread must not reopen on startup");
        assert_eq!(closed.title, "Closed Thread");
        assert_eq!(closed.linked_projects, vec!["proj-b".to_string()]);
        let pinned = app.workspace_threads.get("t_pinned").unwrap();
        assert!(pinned.pinned && pinned.open);
        // Backfill fills a default title even on a closed thread without opening/activating it.
        let newt = app.workspace_threads.get("t_new").unwrap();
        assert!(!newt.open);
        assert_eq!(newt.title, "Derived closed title");
        // Saved active Thread is kept and its latest session is loaded (never the latest closed one).
        assert_eq!(app.workspace_threads.active_thread_id, "t_active");
        assert_eq!(app.active, "s_active");
        assert_eq!(app.apps.get("s_active").unwrap().session.messages.len(), 2);
    }

    #[test]
    fn startup_without_saved_tabs_resumes_into_session_thread() {
        let env = TestEnv::new("notabs");
        let store = env.store();
        write_root_session(&store, &env.workspace, "s_only", "Only Session", "thr_only", 1, 100, 1);

        let ctx = egui::Context::default();
        let app = OmoDesktopApp::new(env.workspace.clone(), &ctx);
        assert_eq!(app.workspace_threads.active_thread_id, "thr_only");
        assert_eq!(app.workspace_threads.threads.len(), 1);
        let t = app.workspace_threads.get("thr_only").unwrap();
        assert!(t.open);
        assert_eq!(t.title, "Only Session");
        assert_eq!(app.active, "s_only");
    }

    #[test]
    fn exec_slash_targets_reply_target_session_and_globals_stay_active() {
        let env = TestEnv::new("slash");
        let store = env.store();
        write_root_session(&store, &env.workspace, "s_peer", "Peer session", "thr_s", 1, 100, 1);
        write_root_session(&store, &env.workspace, "s_cur", "Current session", "thr_s", 2, 200, 1);
        let ws = WorkspaceThreads {
            threads: vec![thread_meta("thr_s", "Slash Thread", true, false, &[], 1)],
            active_thread_id: "thr_s".to_string(),
        };
        save_workspace_threads_atomic(&env.tabs_path(), &ws).unwrap();

        let ctx = egui::Context::default();
        let mut app = OmoDesktopApp::new(env.workspace.clone(), &ctx);
        assert_eq!(app.active, "s_cur");
        app.reply_target = Some(ReplyTarget {
            thread_id: "thr_s".into(),
            session_id: "s_peer".into(),
            subagent_id: None,
            depth: 0,
            role_label: "Orchestrator".into(),
            chain_path: vec![],
        });

        // Scoped command resolves to the sticky ReplyTarget peer session.
        app.exec_slash("/thinking high");
        let peer = app.apps.get("s_peer").expect("peer session loaded from disk");
        assert_eq!(peer.session.reasoning, "high");
        assert_eq!(app.apps.get("s_cur").unwrap().session.reasoning, "auto");
        assert!(app
            .events_by
            .get("s_peer")
            .map(|lines| lines.iter().any(|l| l == "> /thinking high"))
            .unwrap_or(false));
        assert!(!app.events.iter().any(|l| l == "> /thinking high"));

        // Global command resolves to the active session even with a sticky ReplyTarget.
        app.exec_slash("/help");
        assert!(app.events.iter().any(|l| l == "> /help"));
        assert!(!app
            .events_by
            .get("s_peer")
            .map(|lines| lines.iter().any(|l| l == "> /help"))
            .unwrap_or(false));
    }

    #[test]
    fn desktop_heartbeat_ticks_trigger_state_and_surfaces_alerts_in_moore_snapshot() {
        let env = TestEnv::new("mooretick");
        let store = env.store();
        write_root_session(&store, &env.workspace, "s_tick", "Tick session", "thr_tick", 1, 100, 1);
        let ctx = egui::Context::default();
        let mut app = OmoDesktopApp::new(env.workspace.clone(), &ctx);
        assert_eq!(app.active, "s_tick");
        {
            let active = app.apps.get_mut("s_tick").unwrap();
            active.session.trigger_state.trigger("prompt", 1_000);
        }
        assert!(app.tick_triggers_at(61_000), "tick crossing stall threshold must report change");
        {
            let active = app.apps.get("s_tick").unwrap();
            assert_eq!(active.session.trigger_state.last_tick_at_ms, 61_000);
            assert_eq!(active.session.trigger_state.open_alerts().len(), 1);
        }
        app.refresh();
        let snap = app.snapshot.as_ref().expect("snapshot");
        assert_eq!(snap.moore_alerts.len(), 1);
        assert_eq!(snap.moore_alerts[0].role, "debugger");
        assert!(!app.tick_triggers_at(62_000), "deduped tick must not report change");

        {
            let active = app.apps.get_mut("s_tick").unwrap();
            active.session.trigger_state.trigger("tool_result", 63_000);
        }
        app.refresh();
        assert!(app.snapshot.as_ref().unwrap().moore_alerts.is_empty());

        {
            let active = app.apps.get_mut("s_tick").unwrap();
            active.session.automaton.frozen = true;
        }
        assert!(app.tick_triggers_at(70_000), "frozen tick must raise prod-support alert");
        app.refresh();
        let snap = app.snapshot.as_ref().unwrap();
        assert_eq!(snap.moore_alerts.len(), 1);
        assert_eq!(snap.moore_alerts[0].role, "prod-support");
        {
            let active = app.apps.get_mut("s_tick").unwrap();
            active.session.automaton.frozen = false;
        }
        assert!(app.tick_triggers_at(71_000), "healthy tick must auto-clear frozen alert");
        app.refresh();
        assert!(app.snapshot.as_ref().unwrap().moore_alerts.is_empty());
    }

    #[test]
    fn desktop_moore_transition_formatting_includes_causal_parent_child_links() {
        let mut m = omo_core::moore::MooreMachine::new("child");
        m.set_lineage(
            Some("thr_1".into()),
            Some("ses_parent".into()),
            Some(9),
            Some("sub_run".into()),
        );
        let tr = m.step("prompt");
        let line = format_moore_transition(&tr);
        assert!(line.contains("#1 idle --prompt--> thinking (reasoning)"), "{line}");
        assert!(line.contains("thread=thr_1"), "{line}");
        assert!(line.contains("parent=ses_parent#9"), "{line}");
        assert!(line.contains("run=sub_run"), "{line}");
        let root_tr = omo_core::moore::MooreMachine::new("root").step("prompt");
        assert_eq!(
            format_moore_transition(&root_tr),
            "#1 idle --prompt--> thinking (reasoning)"
        );
    }

    #[test]
    fn desktop_snapshot_surfaces_usage_hooks_telemetry_and_env_without_secrets() {
        let env = TestEnv::new("inspectorsnap");
        let prev_or = std::env::var_os("OPENROUTER_API_KEY");
        let prev_dnt = std::env::var_os("DO_NOT_TRACK");
        std::env::set_var("OPENROUTER_API_KEY", "sk-desktop-secret-must-not-appear");
        std::env::set_var("DO_NOT_TRACK", "1");

        let mut app = App::open(&env.workspace, SessionPick::Blank).expect("app");
        app.last_usage = omo_agent::provider::Usage {
            prompt_tokens: 42,
            completion_tokens: 18,
            total_tokens: 60,
        };
        app.hook_log.record(omo_core::hooks::HookExecutionRecord {
            event: omo_core::hooks::HookEvent::PreToolUse,
            rule_name: "guard-bash".into(),
            matcher: Some("bash".into()),
            tool_name: Some("bash".into()),
            session_id: app.session.id.clone(),
            exit_code: Some(2),
            outcome: omo_core::hooks::HookOutcome::Blocked,
            blocked: true,
            fail_open: false,
            duration_ms: 9,
            reason: "policy denied".into(),
            at_unix: 1_797_000_000,
        });
        let snap = build_snapshot(&app);

        match prev_or {
            Some(v) => std::env::set_var("OPENROUTER_API_KEY", v),
            None => std::env::remove_var("OPENROUTER_API_KEY"),
        }
        match prev_dnt {
            Some(v) => std::env::set_var("DO_NOT_TRACK", v),
            None => std::env::remove_var("DO_NOT_TRACK"),
        }

        assert_eq!(snap.last_usage, "42 in / 18 out (60 total)");
        assert!(snap.telemetry_summary.contains("dnt=true"), "{}", snap.telemetry_summary);
        assert!(snap.telemetry_summary.contains("remote_upload=false"), "{}", snap.telemetry_summary);
        assert!(snap.hook_summary.contains("runs=1"), "{}", snap.hook_summary);
        assert!(snap.hook_summary.contains("blocked=1"), "{}", snap.hook_summary);
        assert_eq!(snap.recent_hooks.len(), 1);
        assert_eq!(snap.recent_hooks[0].rule_name, "guard-bash");
        assert_eq!(snap.env_status.len(), omo_core::config::HARNESS_ENV_VARS.len());
        let or_status = snap.env_status.iter().find(|e| e.name == "OPENROUTER_API_KEY").unwrap();
        assert!(or_status.set);
        let serialized_env = serde_json::to_string(&snap.env_status).unwrap();
        assert!(!serialized_env.contains("sk-desktop-secret-must-not-appear"));
    }

    #[test]
    fn slash_new_attaches_active_thread_meta_and_never_orphans() {
        let env = TestEnv::new("slash_new_thread");
        let store = env.store();
        write_root_session(&store, &env.workspace, "s_init", "Initial", "thr_main", 3, 100, 1);
        let ws = WorkspaceThreads {
            threads: vec![thread_meta("thr_main", "Main Thread", true, false, &["proj"], 1)],
            active_thread_id: "thr_main".to_string(),
        };
        save_workspace_threads_atomic(&env.tabs_path(), &ws).unwrap();

        let ctx = egui::Context::default();
        let mut app = OmoDesktopApp::new(env.workspace.clone(), &ctx);
        assert_eq!(app.workspace_threads.active_thread_id, "thr_main");
        assert_eq!(app.active, "s_init");

        app.exec_slash("/new Fresh Investigation");
        let new_id = app.active.clone();
        assert_ne!(new_id, "s_init");

        let new_app = app.apps.get(&new_id).expect("new session in memory");
        assert_eq!(new_app.session.title, "Fresh Investigation");
        let meta = load_session_thread_meta(&new_app.session.meta);
        assert_eq!(meta.thread_id.as_deref(), Some("thr_main"));
        assert_eq!(meta.thread_title.as_deref(), Some("Main Thread"));
        assert!(meta.root_order > 3);

        // Reload from disk to verify persistence and zero orphaning.
        let reloaded = store.load(&new_id).expect("persisted on disk");
        assert_eq!(
            reloaded.meta.get(META_THREAD_ID).map(String::as_str),
            Some("thr_main")
        );
        assert!(app.thread_sessions("thr_main").contains(&new_id));
    }

    #[test]
    fn follow_up_queue_is_preserved_on_error_and_stop_and_spawn_job_queues_when_busy() {
        let env = TestEnv::new("queue_preserve");
        let store = env.store();
        write_root_session(&store, &env.workspace, "s_q", "Queue session", "thr_q", 1, 100, 1);
        let ctx = egui::Context::default();
        let mut app = OmoDesktopApp::new(env.workspace.clone(), &ctx);
        assert_eq!(app.active, "s_q");

        // Simulate an active running turn on s_q.
        let (_tx, rx) = std::sync::mpsc::channel::<WorkerMsg>();
        app.runs.insert(
            "s_q".to_string(),
            RunState {
                rx,
                cancel: Arc::new(AtomicBool::new(false)),
                started: std::time::Instant::now(),
                status: "Thinking...".to_string(),
                title: "Queue session".to_string(),
                live_stream: String::new(),
                live_tool: None,
                live_segments: Vec::new(),
                prompt: Some("first turn".to_string()),
                harness: HarnessKind::Moore,
            },
        );

        // Calling spawn_job while busy MUST queue the Turn prompt cleanly instead of dropping it.
        app.spawn_job(
            "s_q".to_string(),
            WorkerJob::Turn {
                prompt: "follow-up A".to_string(),
                retry: false,
            },
        );
        app.spawn_job(
            "s_q".to_string(),
            WorkerJob::Turn {
                prompt: "follow-up B".to_string(),
                retry: false,
            },
        );
        assert_eq!(
            app.queued_for("s_q"),
            &[
                QueuedFollowUp::Prompt("follow-up A".to_string()),
                QueuedFollowUp::Prompt("follow-up B".to_string()),
            ]
        );

        // Ending the turn in an error MUST preserve the queued follow-ups (not drop/clear them).
        let worker_app = app.apps.remove("s_q").expect("session app");
        app.finish_run("s_q".to_string(), worker_app, Err("HTTP 502 Bad Gateway".to_string()));
        assert!(!app.runs.contains_key("s_q"));
        assert_eq!(
            app.queued_for("s_q"),
            &[
                QueuedFollowUp::Prompt("follow-up A".to_string()),
                QueuedFollowUp::Prompt("follow-up B".to_string()),
            ],
            "queued follow-ups must survive turn error"
        );

        // Ending a subsequent turn with user stop MUST ALSO preserve queued follow-ups.
        let (_tx2, rx2) = std::sync::mpsc::channel::<WorkerMsg>();
        app.runs.insert(
            "s_q".to_string(),
            RunState {
                rx: rx2,
                cancel: Arc::new(AtomicBool::new(true)),
                started: std::time::Instant::now(),
                status: "Stopping...".to_string(),
                title: "Queue session".to_string(),
                live_stream: String::new(),
                live_tool: None,
                live_segments: Vec::new(),
                prompt: Some("retry turn".to_string()),
                harness: HarnessKind::Moore,
            },
        );
        let worker_app2 = app.apps.remove("s_q").expect("session app");
        app.finish_run("s_q".to_string(), worker_app2, Err("Stopped by user.".to_string()));
        assert_eq!(
            app.queued_for("s_q"),
            &[
                QueuedFollowUp::Prompt("follow-up A".to_string()),
                QueuedFollowUp::Prompt("follow-up B".to_string()),
            ],
            "queued follow-ups must survive user stop"
        );
    }

    #[test]
    fn confirm_modal_enter_confirms_and_esc_cancels_and_project_input_handles_focus_and_esc() {
        let env = TestEnv::new("modals");
        let store = env.store();
        write_root_session(&store, &env.workspace, "s_m", "Modal session", "thr_m", 1, 100, 1);
        let ctx = egui::Context::default();
        let mut app = OmoDesktopApp::new(env.workspace.clone(), &ctx);

        // C2C-04: Confirm Clear / Quit modal — Esc cancels, Enter confirms.
        app.pending_confirm = Some(("Quit Oh My OpenCode".to_string(), UiAction::Close));
        let mut esc_input = egui::RawInput::default();
        esc_input.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        ctx.begin_pass(esc_input);
        app.update_ui(&ctx);
        let _ = ctx.end_pass();
        assert!(app.pending_confirm.is_none(), "Esc must cancel confirm modal");
        assert!(!app.allow_close, "Esc cancel must not close app");

        app.pending_confirm = Some(("Quit Oh My OpenCode".to_string(), UiAction::Close));
        let mut enter_input = egui::RawInput::default();
        enter_input.events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        ctx.begin_pass(enter_input);
        app.update_ui(&ctx);
        let _ = ctx.end_pass();
        assert!(app.pending_confirm.is_none(), "Enter must close confirm modal");
        assert!(app.allow_close, "Enter must confirm Quit modal action");

        // Confirm Clear modal with Enter executes /clear and clears messages.
        app.allow_close = false;
        app.pending_confirm = Some(("Clear transcript".to_string(), UiAction::Slash("/clear".into())));
        let mut enter_clear = egui::RawInput::default();
        enter_clear.events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        ctx.begin_pass(enter_clear);
        app.update_ui(&ctx);
        let _ = ctx.end_pass();
        assert!(app.pending_confirm.is_none(), "Enter must confirm Clear modal");
        assert!(
            app.apps.get("s_m").unwrap().session.messages.is_empty(),
            "Enter on Confirm Clear modal must clear session transcript"
        );

        // C2C-05: + Project modal auto-focuses and Esc closes cleanly without stealing composer Enter.
        app.adding_project = true;
        app.focus_project_input = true;
        app.project_draft = "my-repo".to_string();
        app.input = "keep composer draft".to_string();
        ctx.begin_pass(egui::RawInput::default());
        app.update_ui(&ctx);
        let _ = ctx.end_pass();
        assert!(!app.focus_project_input, "focus_project_input must be consumed to focus input");
        assert!(app.adding_project, "+ Project input stays open on focus frame");
        assert!(
            ctx.memory(|m| m.has_focus(egui::Id::new("add_project_input"))),
            "+ Project input must auto-focus on open"
        );

        let mut esc_proj = egui::RawInput::default();
        esc_proj.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        ctx.begin_pass(esc_proj);
        app.update_ui(&ctx);
        let _ = ctx.end_pass();
        assert!(!app.adding_project, "Esc must close + Project input cleanly");
        assert!(app.project_draft.is_empty(), "Esc must discard project draft");
        assert_eq!(app.input, "keep composer draft", "Esc on + Project must not touch composer");
    }

    #[test]
    fn pinned_tab_width_measurement_matches_chrome_and_390px_pass_renders_cleanly() {
        let env = TestEnv::new("narrow390");
        let store = env.store();
        write_root_session(&store, &env.workspace, "s1", "Alpha", "t1", 1, 100, 1);
        write_root_session(&store, &env.workspace, "s2", "Beta", "t2", 2, 200, 1);
        write_root_session(&store, &env.workspace, "s3", "Gamma", "t3", 3, 300, 1);
        let ws = WorkspaceThreads {
            threads: vec![
                thread_meta("t1", "Pinned Thread Title", true, true, &[], 1),
                thread_meta("t2", "Second Thread Title", true, false, &[], 2),
                thread_meta("t3", "Third Thread Title", true, false, &[], 3),
            ],
            active_thread_id: "t2".to_string(),
        };
        save_workspace_threads_atomic(&env.tabs_path(), &ws).unwrap();

        let ctx = egui::Context::default();
        let mut app = OmoDesktopApp::new(env.workspace.clone(), &ctx);
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(390.0, 640.0)));
        ctx.begin_pass(raw);
        app.update_ui(&ctx);
        let _ = ctx.end_pass();

        // Pinned tab chrome is 16px narrower than unpinned (no 20px close slot, +4px right pad).
        let (lp_p, sw_p, g_p, cw_p, rp_p) = thread_tab_chrome_width(true);
        let (lp_u, sw_u, g_u, cw_u, rp_u) = thread_tab_chrome_width(false);
        assert_eq!(lp_p + sw_p + g_p + cw_p + rp_p, 38.0);
        assert_eq!(lp_u + sw_u + g_u + cw_u + rp_u, 54.0);
    }

    #[test]
    fn desktop_main_has_zero_left_sidebar_sessions_panel() {
        let src = include_str!("main.rs");
        let prod_src = src.split("\n#[cfg(test)]").next().unwrap_or(src);
        assert!(
            !prod_src.contains("SidePanel::left"),
            "main.rs must have zero left-sidebar sessions panel"
        );
    }

    #[test]
    fn transcript_long_user_bubble_and_nested_subagents_never_clip_left_edge() {
        let env = TestEnv::new("no_left_clip");
        let store = env.store();
        write_root_session(&store, &env.workspace, "s_clip", "Long Prompt Test", "t_clip", 1, 100, 0);
        let mut sess = store.load("s_clip").unwrap();
        sess.messages.push(omo_core::session::ChatMessage::user(
            "Use the task tool to delegate to subagent_type athena with instruction: \"Use the task tool to run subagent_type explore on this workspace to list files, then answer in 12 words.\" Then summarize in 12 words.",
        ));
        sess.messages.push(omo_core::session::ChatMessage::assistant(
            "Delegated cleanly:\n\n```rust\nfn main() { println!(\"hello turing\"); }\n```\n\n- Bullet item with a long description that must wrap cleanly inside the centered transcript column without shifting left.\n> Quoted summary line that must also stay strictly inside x >= 0.",
            Vec::new(),
        ));
        store.save(&sess).unwrap();

        let ws = WorkspaceThreads {
            threads: vec![thread_meta("t_clip", "Long Prompt Test", true, false, &[], 1)],
            active_thread_id: "t_clip".to_string(),
        };
        save_workspace_threads_atomic(&env.tabs_path(), &ws).unwrap();

        for (w, h) in [(1280.0_f32, 800.0_f32), (960.0_f32, 760.0_f32), (390.0_f32, 844.0_f32)] {
            let ctx = egui::Context::default();
            let mut app = OmoDesktopApp::new(env.workspace.clone(), &ctx);
            if let Some(a) = app.apps.get_mut("s_clip") {
                a.subagents = vec![
                    omo_agent::app::SubagentRun {
                        id: "sa_1".into(),
                        session_id: "ses_d1".into(),
                        parent_id: "s_clip".into(),
                        agent: "athena".into(),
                        kind: "subagent".into(),
                        status: "completed".into(),
                        steps: 2,
                        duration_ms: 420,
                        read_only: false,
                        depth: 1,
                        model: "deepseek".into(),
                        description: "Delegate to explore".into(),
                        prompt: "Delegate to explore".into(),
                        result: "Delegated cleanly to explore with a very long preview string that should wrap cleanly inside the subagent node without pushing any parent layout left of zero.".into(),
                    },
                    omo_agent::app::SubagentRun {
                        id: "sa_2".into(),
                        session_id: "ses_d2".into(),
                        parent_id: "ses_d1".into(),
                        agent: "explore".into(),
                        kind: "subagent".into(),
                        status: "completed".into(),
                        steps: 1,
                        duration_ms: 180,
                        read_only: true,
                        depth: 2,
                        model: "deepseek".into(),
                        description: "List files".into(),
                        prompt: "List files".into(),
                        result: "Found main.rs and workspace files in 12 words cleanly.".into(),
                    },
                ];
            }
            let mut last_out = None;
            for _ in 0..2 {
                let mut raw = egui::RawInput::default();
                raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h)));
                ctx.begin_pass(raw);
                app.update_ui(&ctx);
                last_out = Some(ctx.end_pass());
            }
            let out = last_out.unwrap();
            let mut min_text_x = f32::INFINITY;
            for cs in &out.shapes {
                if let egui::Shape::Text(ts) = &cs.shape {
                    let bx = ts.visual_bounding_rect().left();
                    if bx < min_text_x {
                        min_text_x = bx;
                    }
                    assert!(
                        bx >= -0.5,
                        "text clipped off left edge at {w}x{h}: left={bx} text={:?}",
                        ts.galley.text()
                    );
                }
            }
            assert!(
                min_text_x.is_finite() && min_text_x >= 0.0,
                "expected positive text bounds at {w}x{h}, got min_text_x={min_text_x}"
            );
        }
    }

    #[test]
    fn mailbox_right_panel_renders_inbox_and_outbox_cleanly() {
        struct MailboxEnvGuard(Option<std::ffi::OsString>);
        impl Drop for MailboxEnvGuard {
            fn drop(&mut self) {
                match &self.0 {
                    Some(v) => std::env::set_var(omo_core::mailbox::MAILBOX_DIR_ENV, v),
                    None => std::env::remove_var(omo_core::mailbox::MAILBOX_DIR_ENV),
                }
            }
        }
        let _mb_guard = MailboxEnvGuard(std::env::var_os(omo_core::mailbox::MAILBOX_DIR_ENV));
        let env = TestEnv::new("mailbox_panel");
        let mb_dir = env.dir.join("mailbox");
        std::env::set_var(omo_core::mailbox::MAILBOX_DIR_ENV, &mb_dir);
        let store = omo_core::mailbox::MailboxStore::open(&mb_dir);
        let saved = store
            .send(omo_core::mailbox::MailboxEnvelope::new(
                omo_core::mailbox::MailboxParty {
                    harness: "moorefsm".into(),
                    actor: "debugger".into(),
                    session_id: None,
                    workspace: None,
                },
                omo_core::mailbox::MailboxTarget {
                    harness: Some("turing".into()),
                    actor: None,
                    channel: None,
                    session_id: None,
                },
                omo_core::mailbox::MailboxKind::Task,
                "Sync MooreFSM state",
                "Check checkout.co transition table",
            ))
            .expect("send mailbox envelope");

        let ctx = egui::Context::default();
        let mut app = OmoDesktopApp::new(env.workspace.clone(), &ctx);
        app.right_open = true;
        app.right_tab = RightTab::Mailbox;

        for show_outbox in [false, true] {
            app.mailbox_show_outbox = show_outbox;
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0)));
            ctx.begin_pass(raw);
            app.update_ui(&ctx);
            let out = ctx.end_pass();
            assert!(!out.shapes.is_empty(), "mailbox panel must paint shapes");
        }
        assert!(app.mailbox_cache.is_some(), "mailbox panel must cache disk reads");
        assert!(store.ack(&saved.id).is_ok());
    }
}
