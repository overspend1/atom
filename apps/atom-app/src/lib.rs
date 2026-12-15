//! Atom app: one Slint UI for desktop, Android and iOS. It drives Atom running
//! on a computer (this one through `atom serve --local`, or a paired one through
//! `atom serve`) over the signed `/app/*` protocol.

pub mod client;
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
use std::time::Duration;

const DESKTOP: bool = cfg!(not(any(target_os = "android", target_os = "ios")));

/// One chat row, kept as data; turned into a `ChatItem` when it changes.
#[derive(Default, Clone)]
struct Item {
    kind: &'static str,
    id: String,
    title: String,
    name: String,
    detail: String,
    state: String,
    md: String,
    expanded: bool,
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
    ask: Option<(u64, AskKind)>,
    dirty: Vec<usize>,
    models: Vec<String>,
}

struct State {
    ui: slint::Weak<AppWindow>,
    paired: Vec<store::Computer>,
    conn: Option<Conn>,
    local: bool,
    stack: Vec<String>,
    cwd: String,
    chat: Chat,
    /// Bumped to stop the current event poller.
    epoch: Arc<AtomicU64>,
    toast_gen: u64,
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

fn toast(st: &mut State, ui: &AppWindow, msg: &str) {
    st.toast_gen += 1;
    let g = st.toast_gen;
    ui.set_toast(msg.into());
    let ms = 2500 + 40 * msg.len() as u64;
    slint::Timer::single_shot(Duration::from_millis(ms.min(9000)), move || {
        with(|st, ui| {
            if st.toast_gen == g {
                ui.set_toast("".into());
            }
        });
    });
}

fn go(st: &mut State, ui: &AppWindow, page: &str) {
    if ui.get_page() != page {
        st.stack.push(ui.get_page().to_string());
    }
    ui.set_page(page.into());
    ui.set_toast("".into());
}

fn model_of<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

// ---------------------------------------------------------------- computers

fn show_computers(st: &State, ui: &AppWindow) {
    let mut list = Vec::new();
    if DESKTOP {
        list.push(Computer { name: "This computer".into(), detail: "Sessions run here, in your folders".into(), local: true });
    }
    for c in &st.paired {
        list.push(Computer { name: c.name.as_str().into(), detail: c.conn.url.trim_start_matches("http://").into(), local: false });
    }
    ui.set_computers(model_of(list));
}

fn open_computer(st: &mut State, ui: &AppWindow, i: usize) {
    let local = DESKTOP && i == 0;
    let idx = if DESKTOP { i.wrapping_sub(1) } else { i };
    st.local = local;
    ui.set_projects(model_of(vec![]));
    ui.set_live(model_of(vec![]));
    if local {
        ui.set_computer_name("This computer".into());
        ui.set_computer_detail("".into());
    } else {
        let Some(c) = st.paired.get(idx) else { return };
        st.conn = Some(c.conn.clone());
        ui.set_computer_name(c.name.as_str().into());
        ui.set_computer_detail(c.conn.url.trim_start_matches("http://").into());
    }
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
                        detail = format!("{detail} · {m}");
                    }
                    if !st.local {
                        detail = format!("{} · {detail}", ui.get_computer_detail().split(" · ").next().unwrap_or(""));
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
                Err(e) => toast(st, ui, &e),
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
        .map(|o| {
            let cwd = s(&o["cwd"]);
            let folder = std::path::Path::new(&cwd).file_name().map_or(cwd.clone(), |n| n.to_string_lossy().into_owned());
            SessionRow {
                id: s(&o["sid"]).into(),
                title: s(&o["title"]).into(),
                detail: format!("{folder} · started {}", ago(o["age_s"].as_u64().unwrap_or(0))).into(),
                live: true,
                busy: o["busy"] == true,
            }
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

// ---------------------------------------------------------------- projects

fn browse(st: &mut State, ui: &AppWindow, path: String) {
    if ui.get_page() != "browse" {
        go(st, ui, "browse");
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

fn open_project(st: &mut State, ui: &AppWindow, path: String) {
    let name = std::path::Path::new(&path).file_name().map_or(path.clone(), |n| n.to_string_lossy().into_owned());
    st.cwd = path.clone();
    ui.set_project_name(name.into());
    ui.set_project_path(path.as_str().into());
    ui.set_sessions(model_of(vec![]));
    go(st, ui, "sessions");
    call(st, "/app/sessions", json!({"cwd": path}), |_, ui, v| {
        let rows = v["sessions"]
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
        ui.set_sessions(model_of(rows));
    });
}

fn start_chat(st: &mut State, ui: &AppWindow, resume: String) {
    let auto = ui.get_auto_approve();
    call(st, "/app/open", json!({"cwd": st.cwd, "resume": resume, "auto": auto}), |st, ui, v| {
        let sid = s(&v["sid"]);
        enter_chat(st, ui, sid, s(&v["cwd"]), s(&v["title"]));
    });
}

// ---------------------------------------------------------------- chat

fn enter_chat(st: &mut State, ui: &AppWindow, sid: String, cwd: String, title: String) {
    let name = std::path::Path::new(&cwd).file_name().map_or(cwd.clone(), |n| n.to_string_lossy().into_owned());
    st.cwd = cwd.clone();
    ui.set_project_name(name.into());
    ui.set_project_path(cwd.into());
    if !title.is_empty() || ui.get_page() != "sessions" {
        ui.set_chat_title(title.into());
    }
    st.chat = Chat { sid: sid.clone(), ..Default::default() };
    ui.set_items(st.chat.rows.clone().into());
    ui.set_busy(false);
    ui.set_alive(true);
    ui.set_asking(false);
    ui.set_status("".into());
    ui.set_usage("".into());
    ui.set_model("".into());
    ui.set_models(model_of(vec![]));
    ui.set_model_menu(false);
    ui.set_draft("".into());
    go(st, ui, "chat");
    poll(st, sid);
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
                        std::thread::sleep(Duration::from_millis(45));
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

fn call_state(state: &str) -> &'static str {
    match state.split('(').next().unwrap_or("") {
        "Queued" => "queue",
        "Approval" => "wait",
        "Denied" => "deny",
        "Skipped" | "Cancelled" => "skip",
        "Running" => "run",
        _ => "run",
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

    fn tool(&mut self, id: &str, name: &str, summary: &str) -> usize {
        self.open = None;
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

    fn assistant(&mut self) -> usize {
        match self.open {
            Some(i) => i,
            None => {
                let i = self.push(Item { kind: "assistant", ..Default::default() });
                self.open = Some(i);
                i
            }
        }
    }

    fn note(&mut self, kind: &'static str, text: String) {
        self.open = None;
        self.push(Item { kind, md: text, ..Default::default() });
    }

    fn reset(&mut self) {
        self.items.clear();
        self.by_id.clear();
        self.open = None;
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
                    self.items[i].state = match p["ok"].as_bool() {
                        Some(true) => "ok",
                        Some(false) => "fail",
                        None => "skip",
                    }
                    .into();
                    self.items[i].detail = s(&p["out"]);
                }
                _ => {}
            }
        }
    }

    /// Hands changed rows to the UI.
    fn flush(&mut self) {
        let mut dirty = std::mem::take(&mut self.dirty);
        dirty.sort_unstable();
        for i in dirty {
            let row = to_row(&self.items[i]);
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

fn to_row(it: &Item) -> ChatItem {
    let blocks: Vec<Block> = if it.kind == "assistant" {
        md::blocks(&it.md)
            .into_iter()
            .map(|b| match b {
                md::Block::Prose(p) => Block { code: false, md: styled(&p), text: p.into(), lang: "".into() },
                md::Block::Code { lang, text } => Block { code: true, md: StyledText::default(), text: text.into(), lang: lang.into() },
            })
            .collect()
    } else {
        vec![]
    };
    ChatItem {
        kind: it.kind.into(),
        id: it.id.as_str().into(),
        title: it.title.as_str().into(),
        name: it.name.as_str().into(),
        detail: it.detail.as_str().into(),
        state: it.state.as_str().into(),
        blocks: model_of(blocks),
        text: it.md.as_str().into(),
        expanded: it.expanded,
    }
}

fn apply(st: &mut State, ui: &AppWindow, v: Value) {
    if v["reset"] == true {
        st.chat.reset();
    }
    for e in v["events"].as_array().into_iter().flatten() {
        event(st, ui, e);
    }
    st.chat.flush();
    ui.set_busy(v["busy"] == true);
    if v["alive"] == false {
        ui.set_alive(false);
        ui.set_busy(false);
        ui.set_asking(false);
    }
}

fn event(st: &mut State, ui: &AppWindow, e: &Value) {
    let c = &mut st.chat;
    match e["ev"].as_str().unwrap_or("") {
        "session" => c.history(&e["history"]),
        "state" | "model" => {
            ui.set_model(s(&e["model"]).into());
        }
        "ready" => ui.set_auto_approve(e["auto"] == true),
        "auto" => ui.set_auto_approve(e["on"] == true),
        "stats" => {
            let ctx = e["ctx"].as_u64().unwrap_or(0);
            let limit = e["limit"].as_u64().unwrap_or(0);
            let mut u = if limit > 0 { format!("{} / {} context ({}%)", short(ctx), short(limit), ctx * 100 / limit) } else { String::new() };
            if let Some(cost) = e["cost"].as_f64().filter(|c| *c > 0.0) {
                u = format!("{u} · ${cost:.2}");
            }
            ui.set_usage(u.into());
        }
        "user" | "steered" => {
            c.open = None;
            c.push(Item { kind: "user", md: s(&e["t"]), ..Default::default() });
            if ui.get_chat_title().is_empty() {
                let t: String = s(&e["t"]).chars().take(60).collect();
                ui.set_chat_title(t.into());
            }
            ui.set_busy(true);
            ui.set_status("".into());
        }
        "text_start" => {
            c.open = None;
            c.assistant();
        }
        "text" => {
            let i = c.assistant();
            c.items[i].md.push_str(e["t"].as_str().unwrap_or(""));
            c.touch(i);
            ui.set_status("writing".into());
        }
        "thinking" | "reasoning" => ui.set_status("thinking".into()),
        "status" => ui.set_status(s(&e["t"]).into()),
        "tool" => {
            let i = c.tool(&s(&e["id"]), &s(&e["name"]), &s(&e["summary"]));
            c.items[i].state = "run".into();
            ui.set_status(format!("running {}", s(&e["name"])).into());
        }
        "call" => {
            let i = c.tool(&s(&e["id"]), &s(&e["name"]), &s(&e["summary"]));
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
            c.items[i].detail = s(&e["out"]);
        }
        "ask" => {
            let id = e["ask"].as_u64().unwrap_or(0);
            c.ask = Some((id, AskKind::Ask));
            ui.set_ask_input(false);
            ui.set_ask_summary(s(&e["summary"]).into());
            let (summary, preview) = (s(&e["summary"]), s(&e["preview"]));
            // The preview often repeats the summary's command: show it once.
            let preview = if summary.trim_end().ends_with(preview.trim()) { String::new() } else { preview };
            ui.set_ask_preview(preview.into());
            ui.set_ask_danger(e["danger"] == true);
            ui.set_ask_options(model_of(vec![]));
            ui.set_asking(true);
            ui.set_status("waiting for you".into());
        }
        "input" => {
            let id = e["ask"].as_u64().unwrap_or(0);
            c.ask = Some((id, AskKind::Input));
            ui.set_ask_input(true);
            ui.set_ask_summary(s(&e["prompt"]).into());
            ui.set_ask_preview("".into());
            ui.set_ask_danger(false);
            let opts: Vec<SharedString> = e["options"].as_array().into_iter().flatten().map(|o| s(o).into()).collect();
            ui.set_ask_options(model_of(opts));
            ui.set_asking(true);
            ui.set_status("waiting for you".into());
        }
        "present" => {
            // A plan or summary to read: show it and carry on.
            c.open = None;
            let i = c.assistant();
            c.items[i].md = s(&e["markdown"]);
            c.open = None;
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
            let mut text = String::new();
            for t in e["items"].as_array().into_iter().flatten() {
                let mark = match t["state"].as_str().unwrap_or("") {
                    "done" | "completed" => "✓",
                    "doing" | "in_progress" | "active" => "▸",
                    _ => "○",
                };
                text.push_str(&format!("{mark} {}\n", s(&t["text"])));
            }
            if !text.is_empty() {
                let text = text.trim_end().to_string();
                match c.by_id.get("todos") {
                    Some(&i) if i + 1 == c.items.len() => {
                        c.items[i].md = text;
                        c.touch(i);
                    }
                    _ => {
                        c.open = None;
                        c.by_id.remove("todos");
                        c.push(Item { kind: "note", id: "todos".into(), title: "Plan".into(), md: text, ..Default::default() });
                    }
                }
            }
        }
        "info" => c.note("note", s(&e["t"])),
        "error" => c.note("error", s(&e["t"])),
        "models" => {
            c.models = e["list"].as_array().into_iter().flatten().map(s).collect();
            ui.set_models(model_of(c.models.iter().map(|m| m.as_str().into()).collect()));
        }
        "done" | "idle" => {
            c.open = None;
            ui.set_status("".into());
            ui.set_busy(false);
        }
        "ended" => {
            ui.set_alive(false);
            ui.set_busy(false);
            ui.set_asking(false);
        }
        _ => {}
    }
}

fn cmd(st: &State, body: Value) {
    let mut body = body;
    body["sid"] = st.chat.sid.clone().into();
    call(st, "/app/cmd", body, |_, _, _| {});
}

fn send(st: &mut State, ui: &AppWindow, text: String) {
    let text = text.trim().to_string();
    if text.is_empty() {
        return;
    }
    ui.set_draft("".into());
    if let Some(rest) = text.strip_prefix('/') {
        let (verb, arg) = rest.split_once(' ').map_or((rest, ""), |(a, b)| (a, b.trim()));
        match verb {
            "model" if arg.is_empty() => {
                ui.set_model_menu(true);
                want_models(st, ui);
                return;
            }
            "model" => return cmd(st, json!({"op": "model", "name": arg})),
            "effort" => return cmd(st, json!({"op": "effort", "value": arg})),
            "clear" | "new" => return cmd(st, json!({"op": "clear"})),
            "compact" => return cmd(st, json!({"op": "compact"})),
            "stop" => return cmd(st, json!({"op": "cancel"})),
            _ => {}
        }
    }
    ui.set_busy(true);
    let sid = st.chat.sid.clone();
    call(st, "/app/send", json!({"sid": sid, "text": text}), |_, _, _| {});
}

fn want_models(st: &mut State, ui: &AppWindow) {
    if st.chat.models.is_empty() {
        cmd(st, json!({"op": "models"}));
    } else {
        ui.set_models(model_of(st.chat.models.iter().map(|m| m.as_str().into()).collect()));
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
    if page == "chat" {
        stop_poll(st);
        ui.set_asking(false);
    }
    if page == "computers" {
        return false;
    }
    let to = st.stack.pop().unwrap_or_else(|| "computers".into());
    ui.set_page(to.as_str().into());
    ui.set_toast("".into());
    if to == "projects" {
        load_info(st, ui);
    }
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
                    st.paired.push(store::Computer { name, conn });
                    if let Err(e) = store::save(&st.paired) {
                        toast(st, ui, &format!("Paired, but couldn't save it: {e}"));
                    }
                    ui.set_pair_addr("".into());
                    ui.set_pair_code("".into());
                    show_computers(st, ui);
                    back(st, ui);
                }
                Err(e) => ui.set_pair_error(e.into()),
            }
        },
    );
}

fn mono_font() -> &'static str {
    if cfg!(any(target_os = "macos", target_os = "ios")) {
        "Menlo"
    } else if cfg!(windows) {
        "Consolas"
    } else if cfg!(target_os = "android") {
        "Droid Sans Mono"
    } else {
        "DejaVu Sans Mono"
    }
}

/// Builds the window and wires it up; the caller runs it.
pub fn build() -> AppWindow {
    let ui = AppWindow::new().expect("can't open a window");
    ui.global::<Theme>().set_mono(mono_font().into());
    ui.global::<Theme>().set_touch(!DESKTOP);
    ui.set_desktop(DESKTOP);
    ui.set_version(env!("CARGO_PKG_VERSION").into());
    let paired = store::load();
    ST.with(|s| {
        *s.borrow_mut() = Some(State {
            ui: ui.as_weak(),
            paired,
            conn: None,
            local: false,
            stack: vec![],
            cwd: String::new(),
            chat: Chat::default(),
            epoch: Arc::new(AtomicU64::new(0)),
            toast_gen: 0,
        });
    });
    with(|st, ui| show_computers(st, ui));

    ui.on_back(|| {
        with(|st, ui| back(st, ui));
    });
    ui.on_show_about(|| {
        with(|st, ui| go(st, ui, "about"));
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
            if idx < st.paired.len() {
                st.paired.remove(idx);
                let _ = store::save(&st.paired);
                show_computers(st, ui);
            }
        });
    });
    ui.on_refresh(|| {
        with(load_info);
    });
    ui.on_attach(|sid| {
        with(|st, ui| {
            let sid = sid.to_string();
            call(st, "/app/running", json!({}), move |st, ui, v| {
                let o = v["open"].as_array().into_iter().flatten().find(|o| o["sid"] == sid.as_str()).cloned();
                match o {
                    Some(o) => enter_chat(st, ui, sid, s(&o["cwd"]), s(&o["title"])),
                    None => toast(st, ui, "That session has ended."),
                }
            });
            let _ = ui;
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
    ui.on_new_chat(|| {
        with(|st, ui| {
            ui.set_chat_title("".into());
            start_chat(st, ui, String::new());
        });
    });
    ui.on_resume(|id| {
        with(|st, ui| {
            let title = ui.get_sessions().iter().find(|s| s.id == id).map(|s| s.title.to_string()).unwrap_or_default();
            start_chat(st, ui, id.to_string());
            ui.set_chat_title(title.into());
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
        with(|st, _| {
            let i = i as usize;
            if let Some(it) = st.chat.items.get_mut(i) {
                it.expanded = !it.expanded;
                st.chat.touch(i);
                st.chat.flush();
            }
        });
    });
    ui.on_set_auto(|on| {
        with(|st, _| cmd(st, json!({"op": "auto", "on": on})));
    });
    ui.on_pick_model(|m| {
        with(|st, _| cmd(st, json!({"op": "model", "name": m.to_string()})));
    });
    ui.on_want_models(|| {
        with(want_models);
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
