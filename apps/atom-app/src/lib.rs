//! Atom app: one Slint UI for desktop, Android and iOS. It drives Atom running
//! on a computer (this one through `atom serve --local`, or a paired one through
//! `atom serve`) over the signed `/app/*` protocol.

pub mod client;
pub mod diff;
pub mod highlight;
pub mod md;
pub mod store;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub mod local;

slint::include_modules!();

use client::Conn;
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, ModelRc, SharedString, StyledText, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

const DESKTOP: bool = cfg!(not(any(target_os = "android", target_os = "ios")));
const TEXT_SCALES: [f32; 4] = [0.9, 1.0, 1.12, 1.25];
/// Sessions of the open project listed in the sidebar.
const SIDE_SESSIONS: usize = 8;

/// One chat row, kept as data; turned into a `ChatItem` when it changes.
#[derive(Default)]
struct Item {
    kind: &'static str,
    id: String,
    title: String,
    name: String,
    detail: String,
    state: String,
    md: String,
    expanded: bool,
    tail: bool,
    started: Option<Instant>,
    elapsed: String,
    input: Value,
    /// Rendered blocks, updated in place so a streaming message doesn't rebuild.
    parsed: Vec<md::Block>,
    blocks: Rc<VecModel<Block>>,
    lines: Vec<diff::Line>,
}

#[derive(Clone, Copy, PartialEq)]
enum AskKind {
    Ask,
    Input,
}

#[derive(Default)]
struct Chat {
    sid: String,
    items: Vec<Item>,
    rows: Rc<VecModel<ChatItem>>,
    by_id: HashMap<String, usize>,
    /// The assistant row text is streaming into.
    open: Option<usize>,
    /// The thinking row reasoning is streaming into.
    thinking: Option<usize>,
    ask: Option<(u64, AskKind)>,
    dirty: Vec<usize>,
    models: Vec<String>,
    model: String,
    turn_start: Option<Instant>,
}

#[derive(Clone)]
struct Settings {
    text_size: usize,
    enter_sends: bool,
    auto_default: bool,
    last: String,
}

struct State {
    ui: slint::Weak<AppWindow>,
    paired: Vec<store::Computer>,
    status: Vec<String>,
    conn: Option<Conn>,
    local: bool,
    stack: Vec<String>,
    cwd: String,
    sessions: Vec<SessionRow>,
    chat: Chat,
    settings: Settings,
    confirm: Option<Box<dyn FnOnce(&mut State, &AppWindow)>>,
    /// Bumped to stop the current event poller.
    epoch: Arc<AtomicU64>,
    toast_gen: u64,
    ticker: slint::Timer,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Runs `f` with the app state and window, on the UI thread.
fn with<R>(f: impl FnOnce(&mut State, &AppWindow) -> R) -> Option<R> {
    ST.with(|s| {
        let mut g = s.borrow_mut();
        let st = g.as_mut()?;
        let ui = st.ui.upgrade()?;
        Some(f(st, &ui))
    })
}

/// Work off the UI thread, then `done` back on it.
fn bg<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&mut State, &AppWindow, T) + Send + 'static) {
    std::thread::spawn(move || {
        let r = work();
        let _ = slint::invoke_from_event_loop(move || {
            with(|st, ui| done(st, ui, r));
        });
    });
}

fn s(v: &Value) -> String {
    match v {
        Value::String(x) => x.clone(),
        Value::Null => String::new(),
        x => x.to_string(),
    }
}

fn file_name(p: &str) -> String {
    p.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().filter(|n| !n.is_empty()).unwrap_or(p).to_string()
}

fn toast_as(st: &mut State, ui: &AppWindow, msg: &str, kind: &str) {
    st.toast_gen += 1;
    let g = st.toast_gen;
    ui.set_toast("".into());
    ui.set_toast_kind(kind.into());
    ui.set_toast(msg.into());
    let ms = 2600 + 40 * msg.len() as u64;
    slint::Timer::single_shot(Duration::from_millis(ms.min(9000)), move || {
        with(|st, ui| {
            if st.toast_gen == g {
                ui.set_toast("".into());
            }
        });
    });
}

fn toast(st: &mut State, ui: &AppWindow, msg: &str) {
    toast_as(st, ui, msg, "error");
}

fn go(st: &mut State, ui: &AppWindow, page: &str) {
    if ui.get_page() != page {
        st.stack.push(ui.get_page().to_string());
        // Pages reached again (the sidebar) don't pile up.
        if let Some(i) = st.stack.iter().position(|p| p == page) {
            st.stack.truncate(i);
        }
    }
    ui.set_page(page.into());
    ui.set_toast("".into());
}

fn model_of<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

fn ask_confirm(st: &mut State, ui: &AppWindow, title: &str, body: &str, label: &str, f: impl FnOnce(&mut State, &AppWindow) + 'static) {
    st.confirm = Some(Box::new(f));
    ui.set_confirm_title(title.into());
    ui.set_confirm_body(body.into());
    ui.set_confirm_label(label.into());
    ui.set_confirm_open(true);
}

// ---------------------------------------------------------------- settings

fn load_settings() -> Settings {
    let v = store::settings();
    Settings {
        text_size: v["text_size"].as_u64().map_or(1, |n| (n as usize).min(TEXT_SCALES.len() - 1)),
        enter_sends: v["enter_sends"].as_bool().unwrap_or(true),
        auto_default: v["auto_default"].as_bool().unwrap_or(false),
        last: s(&v["last"]),
    }
}

fn save_settings(st: &State) {
    let x = &st.settings;
    store::save_settings(&json!({"text_size": x.text_size, "enter_sends": x.enter_sends, "auto_default": x.auto_default, "last": x.last}));
}

fn apply_settings(st: &State, ui: &AppWindow) {
    let x = &st.settings;
    ui.global::<Theme>().set_scale(TEXT_SCALES[x.text_size]);
    ui.set_text_size(x.text_size as i32);
    ui.set_enter_sends(x.enter_sends);
    ui.set_auto_default(x.auto_default);
}

// ---------------------------------------------------------------- computers

fn show_computers(st: &State, ui: &AppWindow) {
    let mut list = Vec::new();
    if DESKTOP {
        list.push(Computer { name: "This computer".into(), detail: "Sessions run here, in your folders".into(), local: true, status: "".into() });
    }
    for (i, c) in st.paired.iter().enumerate() {
        list.push(Computer {
            name: c.name.as_str().into(),
            detail: c.conn.url.trim_start_matches("http://").into(),
            local: false,
            status: st.status.get(i).cloned().unwrap_or_default().into(),
        });
    }
    ui.set_computers(model_of(list));
}

/// Checks which paired computers answer, for the badges on the list.
fn ping_all(st: &mut State, ui: &AppWindow) {
    st.status = vec!["checking".into(); st.paired.len()];
    show_computers(st, ui);
    for (i, c) in st.paired.iter().enumerate() {
        let conn = c.conn.clone();
        let url = conn.url.clone();
        bg(
            move || match conn.call("/app/running", &json!({})) {
                Ok(_) => "online",
                // It answered, but no longer knows this device.
                Err(e) if e.contains("isn't paired") => "unpaired",
                Err(_) => "offline",
            },
            move |st, ui, status| {
                if st.paired.get(i).is_some_and(|c| c.conn.url == url) {
                    st.status[i] = status.into();
                    show_computers(st, ui);
                }
            },
        );
    }
}

fn open_computer(st: &mut State, ui: &AppWindow, i: usize) {
    let local = DESKTOP && i == 0;
    let idx = if DESKTOP { i.wrapping_sub(1) } else { i };
    st.local = local;
    st.cwd.clear();
    st.sessions.clear();
    ui.set_projects(model_of(vec![]));
    ui.set_live(model_of(vec![]));
    ui.set_project_path("".into());
    ui.set_side_sessions(model_of(vec![]));
    ui.set_has_computer(true);
    if local {
        ui.set_computer_name("This computer".into());
        ui.set_computer_detail("".into());
        st.settings.last = "local".into();
    } else {
        let Some(c) = st.paired.get(idx) else { return };
        st.conn = Some(c.conn.clone());
        ui.set_computer_name(c.name.as_str().into());
        ui.set_computer_detail(c.conn.url.trim_start_matches("http://").into());
        st.settings.last = c.conn.url.clone();
    }
    save_settings(st);
    go(st, ui, "projects");
    load_info(st, ui);
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn local_conn(st: &State) -> Option<Conn> {
    if st.local { st.conn.clone().filter(|c| c.url.contains("127.0.0.1")) } else { None }
}

fn load_info(st: &mut State, ui: &AppWindow) {
    ui.set_loading(true);
    let conn = st.conn.clone();
    let local = st.local;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let have_local = local_conn(st);
    bg(
        move || -> Result<(Conn, Value), String> {
            let c = if local {
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                {
                    match have_local {
                        // Still alive? Otherwise start it again.
                        Some(c) if c.call("/app/running", &json!({})).is_ok() => c,
                        _ => local::start()?,
                    }
                }
                #[cfg(any(target_os = "android", target_os = "ios"))]
                {
                    return Err("not available on this device".into());
                }
            } else {
                conn.ok_or("no computer")?
            };
            let info = c.call("/app/info", &json!({}))?;
            Ok((c, info))
        },
        |st, ui, r| {
            ui.set_loading(false);
            match r {
                Ok((c, info)) => {
                    st.conn = Some(c);
                    let mut detail = format!("{} · atom {}", s(&info["os"]), s(&info["version"]));
                    if let Some(m) = info["model"].as_str() {
                        detail = format!("{detail} · {}", short_model(m));
                    }
                    if st.local {
                        ui.set_computer_name(format!("This computer ({})", s(&info["name"])).into());
                    }
                    ui.set_computer_detail(detail.into());
                    let projects = info["projects"].as_array().cloned().unwrap_or_default();
                    ui.set_projects(model_of(
                        projects.iter().map(|p| Folder { name: s(&p["name"]).into(), path: s(&p["path"]).into(), git: false }).collect(),
                    ));
                    show_live(ui, &info["open"]);
                    if info["signed_in"] == false {
                        toast(st, ui, "Atom on that computer isn't signed in to a model provider: run `atom login` there.");
                    }
                }
                Err(e) => {
                    // Don't leave an empty project list behind the error.
                    if ui.get_page() == "projects" {
                        ui.set_has_computer(false);
                        if st.stack.last().is_some_and(|p| p == "computers") {
                            st.stack.pop();
                            ui.set_page("computers".into());
                        } else {
                            go(st, ui, "computers");
                        }
                        show_computers(st, ui);
                    }
                    toast(st, ui, &e);
                }
            }
        },
    );
}

fn ago(secs: u64) -> String {
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min", secs / 60),
        _ => format!("{} h", secs / 3600),
    }
}

fn show_live(ui: &AppWindow, open: &Value) {
    let rows = open
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["alive"] != false)
        .map(|o| SessionRow {
            id: s(&o["sid"]).into(),
            title: s(&o["title"]).into(),
            detail: format!("{} · started {}", file_name(&s(&o["cwd"])), ago(o["age_s"].as_u64().unwrap_or(0))).into(),
            live: true,
            busy: o["busy"] == true,
        })
        .collect();
    ui.set_live(model_of(rows));
}

fn call(st: &State, path: &'static str, body: Value, done: impl FnOnce(&mut State, &AppWindow, Value) + Send + 'static) {
    let Some(c) = st.conn.clone() else { return };
    if let Some(ui) = st.ui.upgrade() {
        ui.set_loading(true);
    }
    bg(
        move || c.call(path, &body),
        move |st, ui, r| {
            ui.set_loading(false);
            match r {
                Ok(v) => done(st, ui, v),
                Err(e) => toast(st, ui, &e),
            }
        },
    );
}

/// Refreshes the running list now and then, so the sidebar stays current.
fn refresh_live(st: &State) {
    let Some(c) = st.conn.clone() else { return };
    bg(move || c.call("/app/running", &json!({})), |_, ui, r| {
        if let Ok(v) = r {
            show_live(ui, &v["open"]);
        }
    });
}

// ---------------------------------------------------------------- projects

fn browse(st: &mut State, ui: &AppWindow, path: String) {
    if ui.get_page() != "browse" {
        go(st, ui, "browse");
        ui.set_browse_dirs(model_of(vec![]));
    }
    let body = if path.is_empty() { json!({}) } else { json!({"path": path}) };
    call(st, "/app/ls", body, |_, ui, v| {
        ui.set_browse_path(s(&v["path"]).into());
        ui.set_browse_git(v["git"] == true);
        let base = s(&v["path"]);
        let sep = if base.contains('\\') { '\\' } else { '/' };
        let dirs = v["dirs"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| {
                let name = s(&d["name"]);
                let path = if base.ends_with(sep) { format!("{base}{name}") } else { format!("{base}{sep}{name}") };
                Folder { name: name.into(), path: path.into(), git: d["git"] == true }
            })
            .collect();
        ui.set_browse_dirs(model_of(dirs));
        ui.set_parent_path(s(&v["parent"]).into());
    });
}

fn set_project(st: &mut State, ui: &AppWindow, path: &str) {
    if st.cwd != path {
        st.sessions.clear();
        ui.set_sessions(model_of(vec![]));
        ui.set_side_sessions(model_of(vec![]));
        ui.set_more_sessions(false);
        ui.set_sessions_loaded(false);
    }
    st.cwd = path.to_string();
    // A folder opened for the first time joins the sidebar's list.
    let projects = ui.get_projects();
    if !path.is_empty() && !projects.iter().any(|p| p.path == path) {
        let mut v: Vec<Folder> = projects.iter().collect();
        v.insert(0, Folder { name: file_name(path).into(), path: path.into(), git: false });
        ui.set_projects(model_of(v));
    }
    ui.set_project_name(file_name(path).into());
    ui.set_project_path(path.into());
}

fn load_sessions(st: &mut State, path: String) {
    let Some(c) = st.conn.clone() else { return };
    bg(
        move || c.call("/app/sessions", &json!({"cwd": path})),
        |st, ui, r| match r {
            Ok(v) => {
                st.sessions = v["sessions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|x| SessionRow {
                        id: s(&x["id"]).into(),
                        title: if s(&x["title"]).is_empty() { "Untitled".into() } else { s(&x["title"]).into() },
                        detail: s(&x["age"]).into(),
                        live: false,
                        busy: false,
                    })
                    .collect();
                ui.set_sessions_loaded(true);
                show_sessions(st, ui);
            }
            Err(e) => {
                ui.set_sessions_loaded(true);
                toast(st, ui, &e);
            }
        },
    );
}

fn show_sessions(st: &State, ui: &AppWindow) {
    let f = ui.get_session_filter().to_lowercase();
    let list: Vec<SessionRow> = st.sessions.iter().filter(|r| f.is_empty() || r.title.to_lowercase().contains(&f)).cloned().collect();
    ui.set_sessions(model_of(list));
    ui.set_side_sessions(model_of(st.sessions.iter().take(SIDE_SESSIONS).cloned().collect()));
    ui.set_more_sessions(st.sessions.len() > SIDE_SESSIONS);
}

fn open_project(st: &mut State, ui: &AppWindow, path: String) {
    leave_chat(st, ui);
    set_project(st, ui, &path);
    ui.set_session_filter("".into());
    ui.set_auto_approve(st.settings.auto_default);
    go(st, ui, "sessions");
    load_sessions(st, path);
}

fn start_chat(st: &mut State, ui: &AppWindow, resume: String, first: Option<String>) {
    let auto = ui.get_auto_approve();
    call(st, "/app/open", json!({"cwd": st.cwd, "resume": resume, "auto": auto}), move |st, ui, v| {
        let sid = s(&v["sid"]);
        enter_chat(st, ui, sid, s(&v["cwd"]), s(&v["title"]));
        if let Some(t) = first {
            send(st, ui, t);
        }
    });
}

// ---------------------------------------------------------------- chat

fn enter_chat(st: &mut State, ui: &AppWindow, sid: String, cwd: String, title: String) {
    let reload = st.cwd != cwd || st.sessions.is_empty();
    set_project(st, ui, &cwd);
    if reload {
        load_sessions(st, cwd);
    }
    if !title.is_empty() || ui.get_page() != "sessions" {
        ui.set_chat_title(title.into());
    }
    st.chat = Chat { sid: sid.clone(), ..Default::default() };
    ui.set_items(st.chat.rows.clone().into());
    ui.set_chat_loaded(false);
    ui.set_live_sid(sid.as_str().into());
    ui.set_session_id("".into());
    ui.set_busy(false);
    ui.set_alive(true);
    ui.set_asking(false);
    ui.set_status("".into());
    ui.set_elapsed("".into());
    ui.set_usage("".into());
    ui.set_ctx_pct(0.0);
    ui.set_model("".into());
    ui.set_model_short("".into());
    ui.set_effort("".into());
    ui.set_models(model_of(vec![]));
    ui.set_model_menu(false);
    ui.set_draft("".into());
    ui.set_slash(model_of(vec![]));
    ui.set_todos(model_of(vec![]));
    ui.set_suggestions(model_of(suggestions()));
    go(st, ui, "chat");
    update_title(ui);
    poll(st, sid);
    let me = st.epoch.load(Relaxed);
    let epoch = st.epoch.clone();
    // The turn clock, and the sidebar's running list now and then.
    let mut n = 0u32;
    st.ticker.start(slint::TimerMode::Repeated, Duration::from_secs(1), move || {
        if epoch.load(Relaxed) != me {
            return;
        }
        n += 1;
        with(|st, ui| {
            if let Some(t) = st.chat.turn_start.filter(|_| ui.get_busy()) {
                ui.set_elapsed(dur(t.elapsed()).into());
            }
            if n % 15 == 0 {
                refresh_live(st);
            }
        });
    });
}

fn leave_chat(st: &mut State, ui: &AppWindow) {
    if ui.get_page() == "chat" {
        stop_poll(st);
        st.ticker.stop();
        ui.set_asking(false);
        ui.set_live_sid("".into());
        ui.set_session_id("".into());
        refresh_live(st);
    }
}

fn update_title(ui: &AppWindow) {
    let t = ui.get_chat_title();
    let title = match ui.get_page().as_str() {
        "chat" if !t.is_empty() => format!("{t} — Atom"),
        "chat" | "sessions" => format!("{} — Atom", ui.get_project_name()),
        _ => "Atom".into(),
    };
    ui.set_window_title(title.into());
}

fn suggestions() -> Vec<Suggestion> {
    [
        ("Explain how this project is structured", "Give me a tour of this project: what it does, how it's structured, and where the main pieces live."),
        ("Find and fix a bug", "Look for a bug in this project, explain it, and fix it with a test."),
        ("Review my uncommitted changes", "Review my uncommitted changes (git diff) for bugs and anything I missed."),
        ("Run the tests and fix what fails", "Run this project's tests and fix whatever fails."),
    ]
    .into_iter()
    .map(|(t, p)| Suggestion { title: t.into(), prompt: p.into() })
    .collect()
}

/// Follows a session's events until the chat is left or the session ends.
fn poll(st: &State, sid: String) {
    let Some(conn) = st.conn.clone() else { return };
    let epoch = st.epoch.clone();
    let me = epoch.fetch_add(1, Relaxed) + 1;
    std::thread::spawn(move || {
        let mut after = 0u64;
        let mut fails = 0;
        while epoch.load(Relaxed) == me {
            let r = conn.call("/app/events", &json!({"sid": sid, "after": after, "wait_ms": 20000}));
            if epoch.load(Relaxed) != me {
                break;
            }
            match r {
                Ok(v) => {
                    fails = 0;
                    after = v["next"].as_u64().unwrap_or(after);
                    let alive = v["alive"] != false;
                    let has = v["events"].as_array().is_some_and(|e| !e.is_empty());
                    let _ = slint::invoke_from_event_loop(move || {
                        with(|st, ui| {
                            if st.epoch.load(Relaxed) == me {
                                apply(st, ui, v);
                            }
                        });
                    });
                    if !alive {
                        break;
                    }
                    // Let a stream gather into fewer, bigger updates.
                    if has {
                        std::thread::sleep(Duration::from_millis(40));
                    }
                }
                Err(e) => {
                    fails += 1;
                    let gone = e.contains("no such session");
                    let _ = slint::invoke_from_event_loop(move || {
                        with(|st, ui| {
                            if st.epoch.load(Relaxed) == me {
                                if gone {
                                    ui.set_alive(false);
                                    ui.set_busy(false);
                                } else if fails == 1 {
                                    toast(st, ui, &format!("Connection lost, retrying: {e}"));
                                }
                            }
                        });
                    });
                    if gone {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(if fails < 5 { 1 } else { 4 }));
                }
            }
        }
    });
}

fn stop_poll(st: &State) {
    st.epoch.fetch_add(1, Relaxed);
}

fn short(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{}k", n / 1000)
    } else {
        n.to_string()
    }
}

fn dur(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 10.0 {
        format!("{s:.1}s")
    } else if s < 60.0 {
        format!("{s:.0}s")
    } else {
        format!("{}m {:02}s", s as u64 / 60, s as u64 % 60)
    }
}

/// "anthropic/claude-sonnet-5.5" → "claude-sonnet-5.5"; "ollama:qwen3:8b" → "qwen3:8b".
fn short_model(m: &str) -> String {
    let m = m.rsplit('/').next().unwrap_or(m);
    match m.split_once(':') {
        Some((p, rest)) if !p.contains('-') && !rest.is_empty() && p.len() < 14 => rest.to_string(),
        _ => m.to_string(),
    }
}

fn call_state(state: &str) -> &'static str {
    match state.split('(').next().unwrap_or("") {
        "Queued" => "queue",
        "Approval" => "wait",
        "Denied" => "deny",
        "Skipped" | "Cancelled" => "skip",
        _ => "run",
    }
}

/// A tool's label and icon in the chat.
fn tool_look(name: &str) -> (String, &'static str) {
    let (label, icon) = match name {
        "bash" | "shell" | "job" => ("Run", "terminal"),
        "read" => ("Read", "file"),
        "write" => ("Write", "edit"),
        "edit" | "patch" | "multi_edit" | "multiedit" => ("Edit", "edit"),
        "glob" | "ls" | "files" => ("Find", "search"),
        "grep" | "symbol" | "search" => ("Search", "search"),
        "fetch" | "web" | "web_fetch" | "web_search" => ("Web", "globe"),
        "agent" | "task" => ("Agent", "robot"),
        "todo" => ("Plan", "checklist"),
        "python" => ("Python", "terminal"),
        "peer" => ("Peer", "computer"),
        "skill" => ("Skill", "sparkle"),
        "elevate" => ("Elevate", "lock"),
        n if n.starts_with("mcp__") => return (n.trim_start_matches("mcp__").replace("__", " · "), "wrench"),
        n => return (cap_first(n), "wrench"),
    };
    (label.into(), icon)
}

fn cap_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn icon_path(ui: &AppWindow, key: &str) -> SharedString {
    let i = ui.global::<Icons>();
    match key {
        "terminal" => i.get_terminal(),
        "file" => i.get_file(),
        "edit" => i.get_edit(),
        "search" => i.get_search(),
        "globe" => i.get_globe(),
        "robot" => i.get_robot(),
        "checklist" => i.get_checklist(),
        "computer" => i.get_computer(),
        "sparkle" => i.get_sparkle(),
        "lock" => i.get_lock(),
        _ => i.get_wrench(),
    }
}

impl Chat {
    fn push(&mut self, it: Item) -> usize {
        let i = self.items.len();
        if !it.id.is_empty() {
            self.by_id.insert(it.id.clone(), i);
        }
        self.items.push(it);
        self.dirty.push(i);
        i
    }

    fn touch(&mut self, i: usize) {
        if !self.dirty.contains(&i) {
            self.dirty.push(i);
        }
    }

    fn set_open(&mut self, o: Option<usize>) {
        if self.open != o {
            if let Some(i) = self.open {
                self.touch(i);
            }
            self.open = o;
        }
    }

    /// Ends a thinking row: "Thought for 4.2s".
    fn end_thinking(&mut self) {
        if let Some(i) = self.thinking.take() {
            let it = &mut self.items[i];
            it.state = "ok".into();
            it.title = match it.started {
                Some(t) => format!("Thought for {}", dur(t.elapsed())),
                None => "Thought".into(),
            };
            self.touch(i);
        }
    }

    fn tool(&mut self, id: &str, name: &str, summary: &str) -> usize {
        self.set_open(None);
        self.end_thinking();
        if let Some(&i) = self.by_id.get(id) {
            if !summary.is_empty() {
                self.items[i].title = summary.into();
            }
            if !name.is_empty() {
                self.items[i].name = name.into();
            }
            self.touch(i);
            return i;
        }
        self.push(Item { kind: "tool", id: id.into(), title: summary.into(), name: name.into(), state: "run".into(), ..Default::default() })
    }

    fn set_input(&mut self, i: usize, input: &Value) {
        if !input.is_null() && self.items[i].input != *input {
            self.items[i].input = input.clone();
            self.items[i].lines = diff::from_tool(&self.items[i].name, input);
            self.touch(i);
        }
    }

    /// A tool's output; an edit's numbered hunks replace the diff built from its input.
    fn set_out(&mut self, i: usize, out: String) {
        if matches!(self.items[i].name.as_str(), "edit" | "patch" | "write") {
            let lines = diff::from_unified(&out);
            if !lines.is_empty() {
                self.items[i].lines = lines;
            }
        }
        self.items[i].detail = out;
        self.touch(i);
    }

    fn assistant(&mut self) -> usize {
        match self.open {
            Some(i) => i,
            None => {
                self.end_thinking();
                let i = self.push(Item { kind: "assistant", ..Default::default() });
                self.open = Some(i);
                i
            }
        }
    }

    fn note(&mut self, kind: &'static str, text: String) {
        self.set_open(None);
        self.push(Item { kind, md: text, ..Default::default() });
    }

    fn reset(&mut self) {
        self.items.clear();
        self.by_id.clear();
        self.open = None;
        self.thinking = None;
        self.dirty.clear();
        self.rows.set_vec(vec![]);
    }

    fn history(&mut self, h: &Value) {
        self.reset();
        for p in h.as_array().into_iter().flatten() {
            match p["role"].as_str().unwrap_or("") {
                "user" => {
                    self.open = None;
                    self.push(Item { kind: "user", md: s(&p["text"]), ..Default::default() });
                }
                "assistant" => {
                    self.open = None;
                    let i = self.assistant();
                    self.items[i].md = s(&p["text"]);
                    self.open = None;
                }
                "tool" => {
                    let i = self.tool(&s(&p["id"]), &s(&p["name"]), &s(&p["summary"]));
                    self.set_input(i, &p["input"]);
                    self.items[i].state = match p["ok"].as_bool() {
                        Some(true) => "ok",
                        Some(false) => "fail",
                        None => "skip",
                    }
                    .into();
                    self.set_out(i, s(&p["out"]));
                }
                _ => {}
            }
        }
        self.open = None;
    }

    /// Hands changed rows to the UI.
    fn flush(&mut self, ui: &AppWindow, busy: bool) {
        // The last reply before a user message (or the end) gets the copy row.
        let n = self.items.len();
        for i in 0..n {
            if self.items[i].kind != "assistant" {
                continue;
            }
            let next = self.items[i + 1..].iter().find(|x| x.kind != "note").map(|x| x.kind);
            let tail = !self.items[i].md.trim().is_empty() && (next == Some("user") || (next.is_none() && !(busy && self.open == Some(i))));
            if self.items[i].tail != tail {
                self.items[i].tail = tail;
                self.touch(i);
            }
        }
        let mut dirty = std::mem::take(&mut self.dirty);
        dirty.sort_unstable();
        for i in dirty {
            let streaming = self.open == Some(i);
            let row = to_row(ui, &mut self.items[i], streaming);
            if i < self.rows.row_count() {
                self.rows.set_row_data(i, row);
            } else {
                self.rows.push(row);
            }
        }
    }
}

fn styled(md: &str) -> StyledText {
    StyledText::from_markdown(md).unwrap_or_else(|_| StyledText::from_plain_text(md))
}

fn block_row(b: &md::Block) -> Block {
    let mut r = Block { kind: "prose".into(), ..Default::default() };
    match b {
        md::Block::Prose(p) => {
            r.md = styled(p);
            r.text = p.into();
        }
        md::Block::Heading { level, text } => {
            r.kind = "heading".into();
            r.level = *level as i32;
            r.md = styled(&format!("**{text}**"));
            r.text = text.into();
        }
        md::Block::Code { lang, text } => {
            r.kind = "code".into();
            r.md = styled(&highlight::code_markup(lang, text));
            r.text = text.into();
            r.lang = lang.into();
        }
        md::Block::Quote(q) => {
            r.kind = "quote".into();
            r.md = styled(q);
            r.text = q.into();
        }
        md::Block::Rule => r.kind = "rule".into(),
        md::Block::Table { header, rows } => {
            r.kind = "table".into();
            r.header = model_of(header.iter().map(|c| styled(&format!("**{c}**"))).collect());
            r.rows = model_of(rows.iter().map(|row| TableRow { cells: model_of(row.iter().map(|c| styled(c)).collect()) }).collect());
        }
    }
    r
}

fn to_row(ui: &AppWindow, it: &mut Item, streaming: bool) -> ChatItem {
    if it.kind == "assistant" {
        // Only the blocks that changed are rebuilt: the rest keep their state (selection).
        let next = md::blocks(&it.md);
        for (i, b) in next.iter().enumerate() {
            if it.parsed.get(i) != Some(b) {
                let row = block_row(b);
                if i < it.blocks.row_count() {
                    it.blocks.set_row_data(i, row);
                } else {
                    it.blocks.push(row);
                }
            }
        }
        while it.blocks.row_count() > next.len() {
            it.blocks.remove(it.blocks.row_count() - 1);
        }
        it.parsed = next;
    }
    let (label, icon) = if it.kind == "tool" { tool_look(&it.name) } else { (String::new(), "") };
    let adds = it.lines.iter().filter(|l| l.kind == "add").count();
    let dels = it.lines.iter().filter(|l| l.kind == "del").count();
    // The plan tool shows up in the plan panel instead.
    let kind = if it.kind == "tool" && it.name == "todo" { "hidden" } else { it.kind };
    ChatItem {
        kind: kind.into(),
        id: it.id.as_str().into(),
        title: it.title.as_str().into(),
        name: label.into(),
        icon: if icon.is_empty() { SharedString::new() } else { icon_path(ui, icon) },
        detail: it.detail.as_str().into(),
        state: it.state.as_str().into(),
        blocks: ModelRc::from(it.blocks.clone()),
        text: it.md.as_str().into(),
        expanded: it.expanded,
        streaming,
        tail: it.tail,
        elapsed: it.elapsed.as_str().into(),
        stat_add: if adds > 0 { format!("+{adds}").into() } else { SharedString::new() },
        stat_del: if dels > 0 { format!("−{dels}").into() } else { SharedString::new() },
        lines: model_of(it.lines.iter().map(|l| DiffLine { kind: l.kind.into(), text: l.text.as_str().into(), no: l.no.as_str().into() }).collect()),
    }
}

fn apply(st: &mut State, ui: &AppWindow, v: Value) {
    if v["reset"] == true {
        st.chat.reset();
    }
    for e in v["events"].as_array().into_iter().flatten() {
        event(st, ui, e);
    }
    let busy = v["busy"] == true;
    ui.set_busy(busy);
    if busy && st.chat.turn_start.is_none() {
        st.chat.turn_start = Some(Instant::now());
    }
    st.chat.flush(ui, busy);
    ui.set_chat_loaded(true);
    if v["alive"] == false {
        ui.set_alive(false);
        ui.set_busy(false);
        ui.set_asking(false);
    }
}

fn set_model(st: &mut State, ui: &AppWindow, m: String) {
    ui.set_model_short(short_model(&m).into());
    ui.set_model(m.as_str().into());
    st.chat.model = m;
}

fn event(st: &mut State, ui: &AppWindow, e: &Value) {
    let c = &mut st.chat;
    match e["ev"].as_str().unwrap_or("") {
        "session" => {
            c.history(&e["history"]);
            ui.set_session_id(s(&e["id"]).into());
        }
        "state" => {
            let effort = s(&e["effort"]);
            ui.set_effort(if effort == "default" { String::new() } else { effort }.into());
            set_model(st, ui, s(&e["model"]));
        }
        "model" => set_model(st, ui, s(&e["model"])),
        "ready" => ui.set_auto_approve(e["auto"] == true),
        "auto" => ui.set_auto_approve(e["on"] == true),
        "stats" => {
            let ctx = e["ctx"].as_u64().unwrap_or(0);
            let limit = e["limit"].as_u64().unwrap_or(0);
            let mut u = if limit > 0 { format!("{} / {} tokens", short(ctx), short(limit)) } else { String::new() };
            if let Some(cost) = e["cost"].as_f64().filter(|c| *c > 0.0) {
                u = format!("{u} · ${cost:.2}");
            }
            ui.set_usage(u.into());
            ui.set_ctx_pct(if limit > 0 { ctx as f32 / limit as f32 } else { 0.0 });
        }
        "user" | "steered" => {
            c.set_open(None);
            c.end_thinking();
            c.push(Item { kind: "user", md: s(&e["t"]), ..Default::default() });
            if ui.get_chat_title().is_empty() {
                let t: String = s(&e["t"]).chars().take(60).collect();
                ui.set_chat_title(t.trim().into());
                update_title(ui);
            }
            ui.set_busy(true);
            ui.set_status("".into());
            c.turn_start = Some(Instant::now());
            ui.set_elapsed("0.0s".into());
            refresh_live(st);
        }
        "text_start" => {
            c.set_open(None);
            c.assistant();
        }
        "text" => {
            let i = c.assistant();
            c.items[i].md.push_str(e["t"].as_str().unwrap_or(""));
            c.touch(i);
            ui.set_status("Writing".into());
        }
        "thinking" => {
            if c.thinking.is_none() {
                c.set_open(None);
                let i = c.push(Item { kind: "thinking", title: "Thinking".into(), state: "run".into(), started: Some(Instant::now()), ..Default::default() });
                c.thinking = Some(i);
            }
            ui.set_status("Thinking".into());
        }
        "reasoning" => {
            let i = match c.thinking {
                Some(i) => i,
                None => {
                    c.set_open(None);
                    let i = c.push(Item { kind: "thinking", title: "Thinking".into(), state: "run".into(), started: Some(Instant::now()), ..Default::default() });
                    c.thinking = Some(i);
                    i
                }
            };
            c.items[i].detail.push_str(e["t"].as_str().unwrap_or(""));
            c.touch(i);
            ui.set_status("Thinking".into());
        }
        "status" => ui.set_status(cap_first(&s(&e["t"])).into()),
        "tool" => {
            let i = c.tool(&s(&e["id"]), &s(&e["name"]), &s(&e["summary"]));
            c.set_input(i, &e["input"]);
            c.items[i].state = "run".into();
            c.items[i].started.get_or_insert_with(Instant::now);
            let (label, _) = tool_look(&s(&e["name"]));
            ui.set_status(format!("{label}: {}", s(&e["summary"]).chars().take(80).collect::<String>()).into());
        }
        "call" => {
            let i = c.tool(&s(&e["id"]), &s(&e["name"]), &s(&e["summary"]));
            c.set_input(i, &e["input"]);
            c.items[i].state = call_state(e["state"].as_str().unwrap_or("")).into();
        }
        "tail" => {
            if let Some(&i) = c.by_id.get(&s(&e["id"])) {
                c.items[i].detail = s(&e["t"]);
                c.touch(i);
            }
        }
        "tool_out" => {
            let i = c.tool(&s(&e["id"]), "", "");
            c.items[i].state = if e["ok"] == true { "ok" } else { "fail" }.into();
            c.set_out(i, s(&e["out"]));
            if let Some(t) = c.items[i].started {
                let d = t.elapsed();
                // Instant tools don't need a timer.
                c.items[i].elapsed = if d >= Duration::from_millis(100) { dur(d) } else { String::new() };
            }
        }
        "ask" => {
            let id = e["ask"].as_u64().unwrap_or(0);
            c.ask = Some((id, AskKind::Ask));
            ui.set_ask_input(false);
            ui.set_ask_summary(s(&e["summary"]).into());
            let (summary, preview) = (s(&e["summary"]), s(&e["preview"]));
            let mut lines = diff::from_unified(&preview);
            if lines.is_empty() {
                // A new file's preview is plain text: show the diff built from the waiting call.
                if let Some(it) = c.items.iter().rev().find(|x| x.kind == "tool" && x.state == "wait" && !x.lines.is_empty()) {
                    lines = it.lines.clone();
                }
            }
            // The preview often repeats the summary's command: show it once.
            let preview = if !lines.is_empty() || summary.trim_end().ends_with(preview.trim()) { String::new() } else { preview };
            ui.set_ask_lines(model_of(lines.iter().map(|l| DiffLine { kind: l.kind.into(), text: l.text.as_str().into(), no: l.no.as_str().into() }).collect()));
            ui.set_ask_preview(preview.into());
            ui.set_ask_danger(e["danger"] == true);
            ui.set_ask_options(model_of(vec![]));
            ui.set_asking(true);
            ui.set_status("Waiting for you".into());
        }
        "input" => {
            let id = e["ask"].as_u64().unwrap_or(0);
            c.ask = Some((id, AskKind::Input));
            ui.set_ask_input(true);
            ui.set_ask_summary(s(&e["prompt"]).into());
            ui.set_ask_preview("".into());
            ui.set_ask_lines(model_of(vec![]));
            ui.set_ask_danger(false);
            let opts: Vec<SharedString> = e["options"].as_array().into_iter().flatten().map(|o| s(o).into()).collect();
            ui.set_ask_options(model_of(opts));
            ui.set_asking(true);
            ui.set_status("Waiting for you".into());
        }
        "present" => {
            // A plan or summary to read: show it and carry on.
            c.set_open(None);
            let i = c.assistant();
            c.items[i].md = s(&e["markdown"]);
            c.set_open(None);
            let id = e["ask"].clone();
            if let Some(conn) = st.conn.clone() {
                let sid = c.sid.clone();
                std::thread::spawn(move || conn.call("/app/answer", &json!({"sid": sid, "ask": id, "value": ""})));
            }
        }
        "answered" => {
            if c.ask.is_some_and(|(id, _)| Some(id) == e["ask"].as_u64()) {
                c.ask = None;
                ui.set_asking(false);
            }
        }
        "todos" => {
            let todos: Vec<Todo> = e["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|t| {
                    let known = |x: &str| matches!(x, "done" | "completed" | "doing" | "in_progress" | "active" | "todo" | "pending");
                    let (mut text, mut state) = (s(&t["text"]), s(&t["state"]));
                    // Older servers swapped the two fields.
                    if !known(&state) && known(&text) {
                        std::mem::swap(&mut text, &mut state);
                    }
                    Todo {
                        text: text.into(),
                        state: match state.as_str() {
                            "done" | "completed" => "done",
                            "doing" | "in_progress" | "active" => "doing",
                            _ => "todo",
                        }
                        .into(),
                    }
                })
                .collect();
            let done = todos.iter().filter(|t| t.state == "done").count();
            let current = todos.iter().find(|t| t.state == "doing").or_else(|| todos.iter().find(|t| t.state == "todo")).map(|t| t.text.clone()).unwrap_or_default();
            ui.set_todo_done(done as i32);
            ui.set_todo_current(current);
            ui.set_todos(model_of(todos));
        }
        "info" => c.note("note", s(&e["t"])),
        "error" => c.note("error", s(&e["t"])),
        "models" => {
            c.models = e["list"].as_array().into_iter().flatten().map(s).collect();
            ui.set_models_searching(false);
            show_models(st, ui);
        }
        "done" | "idle" => {
            c.set_open(None);
            c.end_thinking();
            ui.set_status("".into());
            ui.set_busy(false);
            c.turn_start = None;
            // A finished plan folds away.
            let todos = ui.get_todos();
            if todos.row_count() > 0 && ui.get_todo_done() as usize == todos.row_count() {
                ui.set_plan_open(false);
            }
            refresh_live(st);
            // A new chat shows up in the project's list once it has a turn.
            if !st.cwd.is_empty() {
                load_sessions(st, st.cwd.clone());
            }
        }
        "ended" => {
            ui.set_alive(false);
            ui.set_busy(false);
            ui.set_asking(false);
        }
        _ => {}
    }
}

fn show_models(st: &State, ui: &AppWindow) {
    let f = ui.get_model_filter().to_lowercase();
    let cur = &st.chat.model;
    let rows: Vec<ModelRow> = st
        .chat
        .models
        .iter()
        .filter(|m| f.split_whitespace().all(|w| m.to_lowercase().contains(w)))
        .map(|m| {
            let name = short_model(m);
            let hint = m.strip_suffix(name.as_str()).unwrap_or("").trim_end_matches(['/', ':']).to_string();
            ModelRow { id: m.as_str().into(), name: name.into(), hint: hint.into(), current: m == cur || short_model(cur) == short_model(m) && cur.ends_with(m.as_str()) }
        })
        .collect();
    ui.set_models(model_of(rows));
}

fn cmd(st: &State, body: Value) {
    let mut body = body;
    body["sid"] = st.chat.sid.clone().into();
    call(st, "/app/cmd", body, |_, _, _| {});
}

const SLASH: [(&str, &str); 6] = [
    ("model", "Switch the model"),
    ("effort", "Set reasoning effort"),
    ("compact", "Summarise the context to free space"),
    ("clear", "Start the conversation over"),
    ("stop", "Stop the current turn"),
    ("auto", "Toggle auto-approve"),
];

fn slash_menu(ui: &AppWindow, draft: &str) {
    let list: Vec<SlashCmd> = match draft.strip_prefix('/') {
        Some(rest) if !rest.contains(char::is_whitespace) => {
            SLASH.iter().filter(|(n, _)| n.starts_with(rest)).map(|(n, h)| SlashCmd { name: (*n).into(), hint: (*h).into() }).collect()
        }
        _ => vec![],
    };
    ui.set_slash(model_of(list));
}

fn run_slash(st: &mut State, ui: &AppWindow, verb: &str, arg: &str) -> bool {
    match verb {
        "model" if arg.is_empty() => {
            ui.set_model_filter("".into());
            ui.set_model_menu(true);
            want_models(st, ui);
        }
        "model" => cmd(st, json!({"op": "model", "name": arg})),
        "effort" if arg.is_empty() => ui.set_effort_menu(true),
        "effort" => cmd(st, json!({"op": "effort", "value": arg})),
        "clear" | "new" => cmd(st, json!({"op": "clear"})),
        "compact" => cmd(st, json!({"op": "compact"})),
        "stop" => cmd(st, json!({"op": "cancel"})),
        "auto" => {
            let on = !ui.get_auto_approve();
            ui.set_auto_approve(on);
            cmd(st, json!({"op": "auto", "on": on}));
        }
        _ => return false,
    }
    true
}

fn send(st: &mut State, ui: &AppWindow, text: String) {
    let text = text.trim().to_string();
    ui.set_slash(model_of(vec![]));
    if text.is_empty() {
        return;
    }
    ui.set_draft("".into());
    if let Some(rest) = text.strip_prefix('/') {
        let (verb, arg) = rest.split_once(' ').map_or((rest, ""), |(a, b)| (a, b.trim()));
        if run_slash(st, ui, verb, arg) {
            return;
        }
    }
    ui.set_busy(true);
    if st.chat.turn_start.is_none() {
        st.chat.turn_start = Some(Instant::now());
    }
    let sid = st.chat.sid.clone();
    call(st, "/app/send", json!({"sid": sid, "text": text}), |_, _, _| {});
}

fn want_models(st: &mut State, ui: &AppWindow) {
    if st.chat.models.is_empty() {
        ui.set_models_searching(true);
        ui.set_models(model_of(vec![]));
        cmd(st, json!({"op": "models"}));
    } else {
        show_models(st, ui);
    }
}

fn answer(st: &mut State, ui: &AppWindow, value: String) {
    let Some((id, kind)) = st.chat.ask.take() else { return };
    ui.set_asking(false);
    ui.set_status("".into());
    let value: Value = match kind {
        AskKind::Ask => value.into(),
        // "\u{1}skip" from the card means no answer.
        AskKind::Input if value == "\u{1}skip" => Value::Null,
        AskKind::Input => value.into(),
    };
    let sid = st.chat.sid.clone();
    call(st, "/app/answer", json!({"sid": sid, "ask": id, "value": value}), |_, _, _| {});
}

// ---------------------------------------------------------------- navigation

fn back(st: &mut State, ui: &AppWindow) -> bool {
    let page = ui.get_page();
    if page == "computers" {
        return false;
    }
    leave_chat(st, ui);
    let to = st.stack.pop().unwrap_or_else(|| "computers".into());
    ui.set_page(to.as_str().into());
    ui.set_toast("".into());
    match to.as_str() {
        "projects" => load_info(st, ui),
        "sessions" => {
            ui.set_auto_approve(st.settings.auto_default);
            let p = st.cwd.clone();
            load_sessions(st, p);
        }
        "computers" => ping_all(st, ui),
        _ => {}
    }
    update_title(ui);
    true
}

fn pair(st: &mut State, ui: &AppWindow) {
    let addr = ui.get_pair_addr().trim().to_string();
    let code = ui.get_pair_code().trim().to_string();
    if addr.is_empty() || code.is_empty() {
        ui.set_pair_error("Enter the address and the code that `atom serve` printed.".into());
        return;
    }
    ui.set_pair_busy(true);
    ui.set_pair_error("".into());
    let _ = st;
    bg(
        move || client::pair(&addr, &code, &store::device_name()),
        |st, ui, r| {
            ui.set_pair_busy(false);
            match r {
                Ok((name, conn)) => {
                    st.paired.retain(|c| c.conn.url != conn.url);
                    st.paired.push(store::Computer { name: name.clone(), conn });
                    if let Err(e) = store::save(&st.paired) {
                        toast(st, ui, &format!("Paired, but couldn't save it: {e}"));
                    }
                    ui.set_pair_addr("".into());
                    ui.set_pair_code("".into());
                    back(st, ui);
                    toast_as(st, ui, &format!("Paired with {name}"), "ok");
                    let i = st.paired.len() - 1 + usize::from(DESKTOP);
                    open_computer(st, ui, i);
                }
                Err(e) => ui.set_pair_error(e.into()),
            }
        },
    );
}

fn open_url(st: &mut State, ui: &AppWindow, url: &str) {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let (prog, args): (&str, Vec<&str>) = if cfg!(windows) {
            ("cmd", vec!["/c", "start", "", url])
        } else if cfg!(target_os = "macos") {
            ("open", vec![url])
        } else {
            ("xdg-open", vec![url])
        };
        if std::process::Command::new(prog).args(args).spawn().is_ok() {
            return;
        }
    }
    ui.invoke_copy_text(url.into());
    toast_as(st, ui, "Link copied", "ok");
}

/// Builds the window and wires it up; the caller runs it.
pub fn build() -> AppWindow {
    let ui = AppWindow::new().expect("can't open a window");
    ui.global::<Theme>().set_touch(!DESKTOP);
    ui.set_desktop(DESKTOP);
    ui.set_version(env!("CARGO_PKG_VERSION").into());
    ui.set_suggestions(model_of(suggestions()));
    let paired = store::load();
    let settings = load_settings();
    ST.with(|s| {
        *s.borrow_mut() = Some(State {
            ui: ui.as_weak(),
            status: vec![String::new(); paired.len()],
            paired,
            conn: None,
            local: false,
            stack: vec![],
            cwd: String::new(),
            sessions: vec![],
            chat: Chat::default(),
            settings,
            confirm: None,
            epoch: Arc::new(AtomicU64::new(0)),
            toast_gen: 0,
            ticker: slint::Timer::default(),
        });
    });
    with(|st, ui| {
        apply_settings(st, ui);
        ui.set_auto_approve(st.settings.auto_default);
        show_computers(st, ui);
        // Pick up where the last run left off: this computer, or the last paired one.
        let last = st.settings.last.clone();
        let idx = if last == "local" && DESKTOP {
            Some(0)
        } else {
            st.paired.iter().position(|c| c.conn.url == last).map(|i| i + usize::from(DESKTOP))
        };
        match idx {
            Some(i) => open_computer(st, ui, i),
            None if DESKTOP && st.paired.is_empty() => open_computer(st, ui, 0),
            None => ping_all(st, ui),
        }
    });

    ui.on_back(|| {
        with(|st, ui| back(st, ui));
    });
    ui.on_show_settings(|| {
        with(|st, ui| {
            if ui.get_page() != "settings" {
                go(st, ui, "settings");
            }
        });
    });
    ui.on_show_computers(|| {
        with(|st, ui| {
            leave_chat(st, ui);
            go(st, ui, "computers");
            ping_all(st, ui);
            update_title(ui);
        });
    });
    ui.on_add_computer(|| {
        with(|st, ui| {
            ui.set_pair_error("".into());
            go(st, ui, "pair");
        });
    });
    ui.on_do_pair(|| {
        with(pair);
    });
    ui.on_open_computer(|i| {
        with(|st, ui| open_computer(st, ui, i as usize));
    });
    ui.on_remove_computer(|i| {
        with(|st, ui| {
            let idx = if DESKTOP { (i as usize).wrapping_sub(1) } else { i as usize };
            let Some(c) = st.paired.get(idx) else { return };
            let body = format!("This device forgets {}. To use it again, pair with a new code from `atom serve`.", c.name);
            ask_confirm(st, ui, &format!("Remove {}?", c.name), &body, "Remove", move |st, ui| {
                if idx < st.paired.len() {
                    st.paired.remove(idx);
                    if idx < st.status.len() {
                        st.status.remove(idx);
                    }
                    let _ = store::save(&st.paired);
                    show_computers(st, ui);
                }
            });
        });
    });
    ui.on_confirm_ok(|| {
        with(|st, ui| {
            if let Some(f) = st.confirm.take() {
                f(st, ui);
            }
        });
    });
    ui.on_refresh(|| {
        with(load_info);
    });
    ui.on_attach(|sid| {
        with(|st, _| {
            let sid = sid.to_string();
            call(st, "/app/running", json!({}), move |st, ui, v| {
                show_live(ui, &v["open"]);
                let o = v["open"].as_array().into_iter().flatten().find(|o| o["sid"] == sid.as_str()).cloned();
                match o {
                    Some(o) => {
                        leave_chat(st, ui);
                        enter_chat(st, ui, sid, s(&o["cwd"]), s(&o["title"]));
                    }
                    None => toast(st, ui, "That session has ended."),
                }
            });
        });
    });
    ui.on_open_project(|p| {
        with(|st, ui| open_project(st, ui, p.to_string()));
    });
    ui.on_browse(|p| {
        with(|st, ui| browse(st, ui, p.to_string()));
    });
    ui.on_browse_up(|| {
        with(|st, ui| {
            let p = ui.get_parent_path().to_string();
            if !p.is_empty() {
                browse(st, ui, p);
            }
        });
    });
    ui.on_browse_open_here(|| {
        with(|st, ui| {
            let p = ui.get_browse_path().to_string();
            // Replace the browser in the back stack with the project.
            ui.set_page(st.stack.pop().unwrap_or_else(|| "projects".into()).as_str().into());
            open_project(st, ui, p);
        });
    });
    ui.on_filter_sessions(|_| {
        with(|st, ui| show_sessions(st, ui));
    });
    ui.on_new_chat(|| {
        with(|st, ui| {
            if st.cwd.is_empty() {
                return;
            }
            leave_chat(st, ui);
            ui.set_chat_title("".into());
            start_chat(st, ui, String::new(), None);
        });
    });
    ui.on_start_with(|t| {
        with(|st, ui| {
            let t = t.trim().to_string();
            if t.is_empty() || st.cwd.is_empty() {
                return;
            }
            ui.set_new_draft("".into());
            ui.set_chat_title("".into());
            start_chat(st, ui, String::new(), Some(t));
        });
    });
    ui.on_resume(|id| {
        with(|st, ui| {
            leave_chat(st, ui);
            let title = st.sessions.iter().find(|s| s.id == id).map(|s| s.title.to_string()).unwrap_or_default();
            ui.set_chat_title(title.into());
            start_chat(st, ui, id.to_string(), None);
        });
    });
    ui.on_send(|t| {
        with(|st, ui| send(st, ui, t.to_string()));
    });
    ui.on_stop(|| {
        with(|st, _| cmd(st, json!({"op": "cancel"})));
    });
    ui.on_answer(|v| {
        with(|st, ui| answer(st, ui, v.to_string()));
    });
    ui.on_toggle(|i| {
        with(|st, ui| {
            let i = i as usize;
            if let Some(it) = st.chat.items.get_mut(i) {
                it.expanded = !it.expanded;
                st.chat.touch(i);
                st.chat.flush(ui, ui.get_busy());
            }
        });
    });
    ui.on_set_auto(|on| {
        with(|st, _| cmd(st, json!({"op": "auto", "on": on})));
    });
    ui.on_pick_model(|m| {
        with(|st, ui| {
            set_model(st, ui, m.to_string());
            cmd(st, json!({"op": "model", "name": m.to_string()}));
        });
    });
    ui.on_want_models(|| {
        with(want_models);
    });
    ui.on_filter_models(|_| {
        with(|st, ui| show_models(st, ui));
    });
    ui.on_pick_effort(|v| {
        with(|st, ui| {
            ui.set_effort(if v == "default" { SharedString::new() } else { v.clone() });
            cmd(st, json!({"op": "effort", "value": v.to_string()}));
        });
    });
    ui.on_draft_edited(|t| {
        with(|_, ui| slash_menu(ui, &t));
    });
    ui.on_slash_pick(|c| {
        with(|st, ui| {
            ui.set_draft("".into());
            ui.set_slash(model_of(vec![]));
            run_slash(st, ui, &c, "");
        });
    });
    ui.on_compact(|| {
        with(|st, ui| {
            cmd(st, json!({"op": "compact"}));
            toast_as(st, ui, "Compacting the context…", "info");
        });
    });
    ui.on_clear_chat(|| {
        with(|st, ui| {
            ask_confirm(st, ui, "Clear this conversation?", "Atom starts over with an empty context. The old session stays in the project's history.", "Clear", |st, _| {
                cmd(st, json!({"op": "clear"}));
            });
        });
    });
    ui.on_copy_session_id(|| {
        with(|st, ui| {
            let id = ui.get_session_id();
            if !id.is_empty() {
                ui.invoke_copy_text(id);
                toast_as(st, ui, "Session ID copied", "ok");
            }
        });
    });
    ui.on_open_url(|u| {
        with(|st, ui| open_url(st, ui, &u));
    });
    ui.on_set_text_size(|i| {
        with(|st, ui| {
            st.settings.text_size = (i.max(0) as usize).min(TEXT_SCALES.len() - 1);
            apply_settings(st, ui);
            save_settings(st);
        });
    });
    ui.on_set_enter_sends(|on| {
        with(|st, _| {
            st.settings.enter_sends = on;
            save_settings(st);
        });
    });
    ui.on_set_auto_default(|on| {
        with(|st, ui| {
            st.settings.auto_default = on;
            if ui.get_page() != "chat" {
                ui.set_auto_approve(on);
            }
            save_settings(st);
        });
    });
    ui
}

/// Desktop and iOS entry point.
pub fn run() {
    let ui = build();
    ui.run().expect("event loop failed");
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    local::stop();
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    if let Some(p) = app.internal_data_path() {
        store::set_dir(p);
    }
    slint::android::init(app).expect("can't start the Android backend");
    let ui = build();
    ui.run().expect("event loop failed");
}

/// Back button / gesture on phones: true when handled.
pub fn go_back() -> bool {
    with(back).unwrap_or(false)
}
