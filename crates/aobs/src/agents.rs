//! AI agents (Claude Code, Codex) talking to the user through the agent
//! notch (`agent_island`).
//!
//! The agents run `aobs.exe --agent claude|codex` as a hook: it reads the
//! hook's JSON from stdin and hands it to the running aobs over a named pipe.
//! For a permission request it waits for the user's answer from the notch
//! and prints the decision back to the agent; with no answer it prints
//! nothing and the agent asks in its own window as usual.
//!
//! `aobs --say "text"` puts a message of the agent's own there.
//!
//! The hub (main thread) keeps what the notch shows: questions waiting for
//! an answer, finished turns, messages, and which agents are working.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

const PIPE: &str = r"\\.\pipe\aobs-agents";

/// The pipe's name (tests use their own).
fn pipe_name() -> String {
    std::env::var("AOBS_AGENT_PIPE").unwrap_or_else(|_| PIPE.to_string())
}
/// A turn that ran this long without a word from its hooks is over (a hook
/// went missing, the agent was killed).
const WORK_STALE: Duration = Duration::from_secs(20 * 60);
/// Read things are dropped from the list; unread ones go after this long.
const KEEP_UNREAD: Duration = Duration::from_secs(45 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Agent {
    Claude,
    Codex,
    /// `aobs --say` from somewhere else.
    #[default]
    Other,
}

impl Agent {
    pub fn parse(s: &str) -> Agent {
        match s.to_ascii_lowercase().as_str() {
            "claude" | "claude-code" => Agent::Claude,
            "codex" => Agent::Codex,
            _ => Agent::Other,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Other => "other",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "Claude",
            Agent::Codex => "Codex",
            Agent::Other => "aobs",
        }
    }
}

// ------------------------------------------------------------------ view --

/// What one line of the notch is about.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// Wants permission: the tool and what it will do. `live`: the agent is
    /// waiting for the answer here (else it asks in its own window).
    Ask { tool: String, what: String, live: bool },
    /// The turn is over: the start of the agent's last message.
    Done { text: String },
    /// The agent's own message (`--say`) or a notification.
    Say { title: String, text: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ItemView {
    pub id: u64,
    pub agent: Agent,
    /// Which Claude app: "" the usual one, else the clone's name.
    pub app: String,
    /// The project folder's name.
    pub project: String,
    /// The session's name in the agent ("" not known).
    pub title: String,
    pub kind: Kind,
    /// Seconds since it came.
    pub age: f32,
    /// For a live question: the share of the waiting time left (1 → 0).
    pub left: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Working {
    /// Names the session (a click opens it).
    pub key: u64,
    pub agent: Agent,
    pub app: String,
    pub project: String,
    /// The session's name in the agent ("" not known).
    pub title: String,
    /// Seconds since the turn started.
    pub secs: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// Questions first (live ones on top), then the newest.
    pub items: Vec<ItemView>,
    pub working: Vec<Working>,
}

impl View {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.working.is_empty()
    }

    pub fn asking(&self) -> bool {
        self.items.iter().any(|i| matches!(i.kind, Kind::Ask { live: true, .. }))
    }
}

/// The agents page and the notch: hooks in place (None = agent not
/// installed) and what the notch shows.
#[derive(Clone, Debug, Default)]
pub struct State {
    pub claude: Option<bool>,
    pub codex: Option<bool>,
    /// Codex has our hooks but the user hasn't approved them there yet.
    pub codex_review: bool,
    pub cfg: crate::config::AgentsCfg,
    pub view: View,
}

impl State {
    /// What the notch shows: without "show while they work", no working
    /// sessions.
    pub fn shown(&self) -> std::borrow::Cow<'_, View> {
        if self.cfg.work || self.view.working.is_empty() {
            std::borrow::Cow::Borrowed(&self.view)
        } else {
            std::borrow::Cow::Owned(View { items: self.view.items.clone(), working: Vec::new() })
        }
    }

    /// The agent's switch: hooks in place and listened to.
    pub fn on(&self, a: Agent) -> bool {
        let installed = match a {
            Agent::Claude => self.claude,
            Agent::Codex => self.codex,
            Agent::Other => return true,
        };
        installed == Some(true) && self.cfg.listens(a)
    }
}

// ------------------------------------------------------------ messages --

/// One message from a hook or `--say`, as it came over the pipe.
struct Incoming {
    msg: Value,
    /// Names this connection (a question's hook that hangs up says so).
    token: u64,
    /// For a permission request: where the answer goes (Some(allow) or
    /// None = "ask in your own window").
    reply: Option<mpsc::Sender<Option<bool>>>,
}

static QUEUE: Mutex<Vec<Incoming>> = Mutex::new(Vec::new());
static TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

// -------------------------------------------------------------- server --

/// Listen on the pipe (running instance). `wake` nudges the main loop.
pub fn start_server(wake: fn()) {
    let _ = std::thread::Builder::new().name("aobs-agents".into()).spawn(move || serve(wake));
}

fn serve(wake: fn()) {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE};
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    let name = HSTRING::from(pipe_name());
    // As admin, the hooks (plain processes) must still get in. Lives as
    // long as the listener: never freed.
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let open = crate::admin::open_to_user_sddl().is_some_and(|sddl| unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(sddl), SDDL_REVISION_1, &mut sd, None).is_ok()
    });
    let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: false.into() };
    loop {
        let h: HANDLE = unsafe {
            CreateNamedPipeW(
                &name,
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                16 * 1024,
                64 * 1024,
                0,
                open.then_some(&sa as *const _),
            )
        };
        if h.is_invalid() {
            crate::applog::line("agents: pipe not created");
            std::thread::sleep(Duration::from_secs(5));
            continue;
        }
        let ok = match unsafe { ConnectNamedPipe(h, None) } {
            Ok(()) => true,
            Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
        };
        if !ok {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(h);
            }
            continue;
        }
        let raw = h.0 as isize;
        let _ = std::thread::Builder::new().name("aobs-agent-conn".into()).spawn(move || {
            use std::os::windows::io::FromRawHandle;
            let f = unsafe { File::from_raw_handle(raw as *mut std::ffi::c_void) };
            handle(f, wake);
        });
    }
}

/// The client hung up (the hook was stopped, the agent asked elsewhere).
fn gone(f: &File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::PeekNamedPipe;
    let h = HANDLE(f.as_raw_handle());
    unsafe { PeekNamedPipe(h, None, 0, None, None, None).is_err() }
}

fn handle(f: File, wake: fn()) {
    let mut line = String::new();
    {
        let mut r = BufReader::new((&f).take(512 * 1024));
        if r.read_line(&mut line).is_err() {
            return;
        }
    }
    let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else { return };
    let ask = msg.get("hook").and_then(|h| h.get("hook_event_name")).and_then(Value::as_str) == Some("PermissionRequest");
    let token = TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if !ask {
        QUEUE.lock().unwrap().push(Incoming { msg, token, reply: None });
        wake();
        return;
    }
    let (tx, rx) = mpsc::channel();
    QUEUE.lock().unwrap().push(Incoming { msg, token, reply: Some(tx) });
    wake();
    let answer = loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(a) => break a,
            Err(mpsc::RecvTimeoutError::Disconnected) => break None,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if gone(&f) {
                    // Tell the hub, so the question leaves the notch.
                    QUEUE.lock().unwrap().push(Incoming { msg: json!({"kind": "gone"}), token, reply: None });
                    wake();
                    return;
                }
            }
        }
    };
    let out = json!({ "answer": answer });
    let mut f = f;
    let _ = writeln!(f, "{out}");
    let _ = f.flush();
}

// -------------------------------------------------------------- client --

fn connect() -> Option<File> {
    for _ in 0..25 {
        match std::fs::OpenOptions::new().read(true).write(true).open(pipe_name()) {
            Ok(f) => return Some(f),
            // ERROR_PIPE_BUSY: between two listeners; try again in a moment.
            Err(e) if e.raw_os_error() == Some(231) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return None,
        }
    }
    None
}

/// Every process: (pid, parent pid, exe name).
fn processes() -> Vec<(u32, u32, String)> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            out.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..n])));
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// The agent's own process (Claude Code runs its hooks itself, no shell).
fn agent_pid() -> u32 {
    if let Some(p) = std::env::var("CLAUDE_PID").ok().and_then(|s| s.trim().parse().ok()) {
        return p;
    }
    let me = std::process::id();
    processes().iter().find(|p| p.0 == me).map_or(0, |p| p.1)
}

/// The Claude app's session this hook runs for (`local_…`), if any.
fn host_session() -> String {
    let s = std::env::var("CLAUDE_CODE_HOST_SESSION_ID").unwrap_or_default();
    if valid_host(&s) {
        s
    } else {
        String::new()
    }
}

fn valid_host(s: &str) -> bool {
    s.strip_prefix("local_").is_some_and(|r| (1..=64).contains(&r.len()) && r.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

/// Which Claude app runs the session: "" for the usual one, else the
/// clone's data folder name ("Personal"), from where its Claude Code lives
/// (`<data folder>\claude-code\<version>\…`).
fn app_label() -> String {
    if std::env::var("CLAUDE_CODE_ENTRYPOINT").as_deref() != Ok("claude-desktop") {
        return String::new();
    }
    // Newer Claude Code no longer sets CLAUDE_CODE_EXECPATH: then the
    // agent process's own exe tells.
    let exe = std::env::var("CLAUDE_CODE_EXECPATH")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| crate::apps::process_path(agent_pid()))
        .unwrap_or_default();
    label_of(&exe)
}

fn label_of(exe: &str) -> String {
    let low = exe.to_ascii_lowercase();
    let Some(i) = low.find(r"\claude-code\") else { return String::new() };
    let dir = &exe[..i];
    let name = dir.rsplit(['\\', '/']).next().unwrap_or("");
    let n = name.to_ascii_lowercase();
    if n.is_empty() || n == "claude" || n.starts_with("claude_") {
        String::new()
    } else {
        name.to_string()
    }
}

/// The window the agent lives in: the first of our ancestors with a
/// visible top-level window (the terminal, the Claude app, the editor).
fn agent_window() -> isize {
    let parent: HashMap<u32, u32> = processes().into_iter().map(|p| (p.0, p.1)).collect();
    let wins = crate::win::top_level_windows();
    let mut pid = std::process::id();
    for _ in 0..12 {
        let Some(&pp) = parent.get(&pid) else { break };
        if pp == 0 || pp == pid {
            break;
        }
        pid = pp;
        let found = wins.iter().copied().find(|&w| {
            crate::win::window_pid(w) == pid && crate::win::is_visible(w) && !crate::win::is_auxiliary(w) && owner(w) == 0 && !crate::win::window_text(w).is_empty()
        });
        if let Some(w) = found {
            return w;
        }
    }
    0
}

fn owner(w: isize) -> isize {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindow, GW_OWNER};
    unsafe { GetWindow(crate::win::h(w), GW_OWNER).map_or(0, |h| h.0 as isize) }
}

/// `aobs --agent <claude|codex>`: run as an agent's hook.
pub fn hook_main(agent: &str) -> i32 {
    let agent = Agent::parse(agent);
    let mut input = String::new();
    let _ = std::io::stdin().take(4 * 1024 * 1024).read_to_string(&mut input);
    let Ok(hook) = serde_json::from_str::<Value>(input.trim()) else { return 0 };
    let event = hook.get("hook_event_name").and_then(Value::as_str).unwrap_or("").to_string();
    // Tool calls come often and fast: no window lookup for them.
    let tool_event = matches!(event.as_str(), "PreToolUse" | "PostToolUse" | "PostToolUseFailure" | "PermissionDenied");
    let hwnd = if tool_event { 0 } else { agent_window() };
    // Only what the notch uses travels (tool output can be huge).
    let mut slim = serde_json::Map::new();
    for k in [
        "hook_event_name",
        "session_id",
        "cwd",
        "tool_name",
        "tool_input",
        "message",
        "title",
        "notification_type",
        "last_assistant_message",
        "source",
        "reason",
        "agent_id",
        "permission_mode",
        "transcript_path",
    ] {
        if let Some(v) = hook.get(k) {
            slim.insert(k.into(), v.clone());
        }
    }
    // The agent's process (to see whether a tool call has started): told
    // once a turn is enough.
    let pid = if !tool_event {
        agent_pid()
    } else {
        std::env::var("CLAUDE_PID").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
    };
    // The session's name (a renamed session gets it on its next turn).
    let title = if tool_event { String::new() } else { session_title(agent, &hook) };
    let msg = json!({
        "kind": "hook", "agent": agent.id(), "ts": now_ms(), "hwnd": hwnd, "hook": Value::Object(slim),
        "host": host_session(), "app": app_label(), "pid": pid, "title": title,
    });
    let answer = exchange(&msg, event == "PermissionRequest");
    match event.as_str() {
        "SessionStart" => {
            let out = json!({
                "hookSpecificOutput": {
                    "hookEventName": "SessionStart",
                    "additionalContext": say_hint(),
                }
            });
            println!("{out}");
        }
        "PermissionRequest" => {
            if let Some(allow) = answer {
                let decision = if allow {
                    json!({ "behavior": "allow" })
                } else {
                    json!({ "behavior": "deny", "message": "The user declined this in the aobs notch." })
                };
                let out = json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": decision } });
                println!("{out}");
            }
        }
        _ => {}
    }
    0
}

/// The session's name as the agent shows it: Claude Code keeps it in the
/// transcript (`custom-title`, the newest wins), Codex in its
/// `session_index.jsonl` (by thread id). "" when there's none.
fn session_title(agent: Agent, hook: &Value) -> String {
    let s = |k: &str| hook.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let (path, key, id) = match agent {
        Agent::Claude => (PathBuf::from(s("transcript_path")), "customTitle", String::new()),
        Agent::Codex => match codex_hooks() {
            Some(h) => (h.with_file_name("session_index.jsonl"), "thread_name", s("session_id")),
            None => return String::new(),
        },
        Agent::Other => return String::new(),
    };
    let Ok(f) = File::open(&path) else { return String::new() };
    title_in(BufReader::new(f), key, &id)
}

/// The last `key` in a JSON-lines file (of the line whose "id" is `id`,
/// when given). Lines without the key aren't parsed.
fn title_in(r: impl BufRead, key: &str, id: &str) -> String {
    let needle = format!("\"{key}\"");
    let mut out = String::new();
    for line in r.lines().map_while(Result::ok) {
        if !line.contains(&needle) || (!id.is_empty() && !line.contains(id)) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        if !id.is_empty() && v.get("id").and_then(Value::as_str) != Some(id) {
            continue;
        }
        if let Some(t) = v.get(key).and_then(Value::as_str).filter(|t| !t.trim().is_empty()) {
            out = t.trim().to_string();
        }
    }
    out
}

/// Send one message to the running aobs; with `wait`, read the user's
/// answer back (None: no answer, the agent asks in its own window).
fn exchange(msg: &Value, wait: bool) -> Option<bool> {
    let mut f = connect()?;
    writeln!(f, "{msg}").ok()?;
    let _ = f.flush();
    if !wait {
        return None;
    }
    let mut line = String::new();
    BufReader::new(f).read_line(&mut line).ok()?;
    serde_json::from_str::<Value>(line.trim()).ok()?.get("answer")?.as_bool()
}

/// Told to the agent when a session starts.
fn say_hint() -> String {
    format!(
        "The user runs aobs, a tray app that shows a notch at the top of their screen. Your permission requests and \
         finished turns already appear there on their own. To put a short message of your own there (for example to \
         ask the user to look at something, or to give a step of a test), run: {} --say \"text\" (optionally \
         --title \"title\"). Keep it under 100 characters, in the user's language. Use it sparingly.",
        hook_exe()
    )
}

/// `aobs --say <text> [--title <t>] [--agent <a>]`.
pub fn say_main(args: &[String]) -> i32 {
    let mut text = String::new();
    let mut title = String::new();
    let mut agent = None;
    let mut it = args.iter().skip_while(|a| *a != "--say").skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--title" => title = it.next().cloned().unwrap_or_default(),
            "--agent" => agent = it.next().map(|s| Agent::parse(s)),
            _ if text.is_empty() => text = a.clone(),
            _ => {}
        }
    }
    if text.trim().is_empty() {
        eprintln!("{}", crate::i18n::tr("aobs --say \"текст\" [--title \"заголовок\"]"));
        return 2;
    }
    let agent = agent.unwrap_or_else(|| {
        if std::env::var_os("CLAUDECODE").is_some() || std::env::var_os("CLAUDE_CODE_ENTRYPOINT").is_some() {
            Agent::Claude
        } else if std::env::vars_os().any(|(k, _)| k.to_string_lossy().starts_with("CODEX_")) {
            Agent::Codex
        } else {
            Agent::Other
        }
    });
    let cwd = std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let msg = json!({
        "kind": "say", "agent": agent.id(), "ts": now_ms(), "hwnd": agent_window(),
        "text": text, "title": title, "cwd": cwd, "host": host_session(), "app": app_label(),
    });
    match connect() {
        Some(mut f) => {
            let _ = writeln!(f, "{msg}");
            0
        }
        None => {
            eprintln!("{}", crate::i18n::tr("aobs не запущен"));
            1
        }
    }
}

// ----------------------------------------------------------------- hub --

struct Item {
    id: u64,
    agent: Agent,
    app: String,
    project: String,
    session: String,
    /// The Claude app's session (`local_…`): a click opens it there.
    host: String,
    kind: Kind,
    at: Instant,
    hwnd: isize,
    reply: Option<mpsc::Sender<Option<bool>>>,
    token: u64,
    /// A live question goes back to the agent's window then.
    deadline: Option<Instant>,
    /// tool + input, to tell which question a tool call answered.
    tool_key: String,
    /// A live question about a shell command: the hook's time (ms). Once
    /// the agent starts a shell after it, the person answered in the
    /// agent's window (the hook isn't told, nor are we).
    shell_ts: Option<u64>,
}

/// A tool call announced (PreToolUse) and not done yet. Some asks never
/// reach the hooks (after auto mode's check, Claude asks the person only):
/// a call that hasn't started by `due` is taken for a question.
struct Pending {
    key: String,
    tool: String,
    what: String,
    /// Hook time of the announcement (ms).
    ts: u64,
    /// None: never guessed (only a real dialog makes it a question).
    due: Option<Instant>,
    /// A shell command: started once the agent has a new child process.
    shell: bool,
}

struct Session {
    agent: Agent,
    app: String,
    project: String,
    host: String,
    hwnd: isize,
    /// The agent's own process.
    pid: u32,
    working: Option<Instant>,
    last_seen: Instant,
    /// The last turn's end (hook time): older "working" news is stale
    /// (async hooks may come out of order).
    stopped_ts: u64,
    pending: Vec<Pending>,
    /// Tool calls that ended lately (key, hook time): their announcement
    /// may come after the end (async hooks), and then it's no question.
    finished: Vec<(String, u64)>,
    /// The session's name in the agent ("" not known yet).
    title: String,
    /// The agent process's start time (ms), 0: not watched. Once that
    /// process is gone (the agent closed, or killed) the session ends: no
    /// SessionEnd comes then.
    born: u64,
    /// The newest hook time seen (ms).
    last_ts: u64,
    /// The agent's transcript: a turn stopped by the person (Esc, the stop
    /// button) shows only there, no Stop hook comes.
    transcript: String,
    /// How far the transcript is read (None: from its end on next look).
    read_to: Option<u64>,
    /// A Codex helper thread (no transcript: titles, memories, run beside
    /// the user's thread in the same folder): not shown working or done.
    helper: bool,
}

impl Session {
    fn new(agent: Agent, app: String, project: String, host: String) -> Session {
        Session {
            agent,
            app,
            project,
            host,
            hwnd: 0,
            pid: 0,
            working: None,
            last_seen: Instant::now(),
            stopped_ts: 0,
            pending: Vec::new(),
            finished: Vec::new(),
            title: String::new(),
            born: 0,
            last_ts: 0,
            transcript: String::new(),
            read_to: None,
            helper: false,
        }
    }
}

/// The agent process `pid` runs: its start time (ms) when it's the agent
/// itself (not a shell between it and its hooks), else 0.
fn agent_born(pid: u32) -> u64 {
    let exe = crate::apps::process_path(pid).unwrap_or_default();
    let name = exe.rsplit(['\\', '/']).next().unwrap_or("").to_ascii_lowercase();
    if !["claude.exe", "codex.exe", "node.exe"].contains(&name.as_str()) {
        return 0;
    }
    born_ms(pid).unwrap_or(0)
}

/// A running process's start time (ms); None once it has ended.
fn born_ms(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut code = 0u32;
        let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let ok = GetExitCodeProcess(h, &mut code).is_ok() && GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok();
        let _ = CloseHandle(h);
        // STILL_ACTIVE
        (ok && code == 259).then(|| ((c.dwHighDateTime as u64) << 32 | c.dwLowDateTime as u64).saturating_sub(116_444_736_000_000_000) / 10_000)
    }
}

fn file_len(p: &str) -> Option<u64> {
    (!p.is_empty()).then(|| std::fs::metadata(p).ok().map(|m| m.len())).flatten()
}

/// "2026-12-10T04:45:22.404Z" → ms since 1970.
fn iso_ms(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    let n = |a: usize, z: usize| s.get(a..z)?.parse::<i64>().ok();
    if b.len() < 19 || b[4] != b'-' || b[10] != b'T' {
        return None;
    }
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (hh, mm, ss) = (n(11, 13)?, n(14, 16)?, n(17, 19)?);
    let ms = if b.get(19) == Some(&b'.') { n(20, 23).unwrap_or(0) } else { 0 };
    // Days from the civil date (Howard Hinnant's algorithm).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(((days * 24 + hh) * 60 + mm) * 60 * 1000 + ss * 1000 + ms).ok()
}

/// A transcript line telling the person stopped the turn: its time (ms,
/// 0 if it has none).
fn stop_mark(line: &str) -> Option<u64> {
    if !line.contains("interrupted") && !line.contains("turn_aborted") {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    let ty = v.get("type").and_then(Value::as_str).unwrap_or("");
    let claude = ty == "user"
        && (v.get("interruptedByCancel").and_then(Value::as_bool) == Some(true)
            || v.pointer("/message/content/0/text").and_then(Value::as_str).is_some_and(|t| t.starts_with("[Request interrupted by user")));
    let codex = ty == "event_msg" && v.pointer("/payload/type").and_then(Value::as_str) == Some("turn_aborted");
    (claude || codex).then(|| v.get("timestamp").and_then(Value::as_str).and_then(iso_ms).unwrap_or(0))
}

/// New whole lines of the transcript since `from`: the newest stop mark
/// in them (its time) and where reading got to.
fn read_stops(path: &str, from: u64) -> (Option<u64>, u64) {
    use std::io::{Seek, SeekFrom};
    let Some(len) = file_len(path) else { return (None, from) };
    if len <= from {
        return (None, len);
    }
    // A huge jump (a big tool result): only its end matters.
    let start = from.max(len.saturating_sub(4 * 1024 * 1024));
    let Ok(mut f) = File::open(path) else { return (None, from) };
    let mut buf = Vec::new();
    if f.seek(SeekFrom::Start(start)).is_err() || f.take(len - start).read_to_end(&mut buf).is_err() {
        return (None, from);
    }
    let Some(end) = buf.iter().rposition(|&c| c == b'\n') else { return (None, from) };
    let mark = String::from_utf8_lossy(&buf[..end]).lines().filter_map(stop_mark).max();
    (mark, start + end as u64 + 1)
}

/// How long a tool call may go unstarted before it counts as waiting for
/// the person (None: never guessed).
fn guess_after(tool: &str) -> Option<(f32, bool)> {
    match tool {
        "Bash" | "PowerShell" => Some((5.0, true)),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => Some((4.0, false)),
        "WebFetch" => Some((15.0, false)),
        _ => None,
    }
}

/// Whether the person can be asked about this call in this permission
/// mode. In auto mode a call may sit in the safety check for a minute
/// without asking anyone: no guessing there (a real dialog still comes
/// as a `permission_prompt` notification).
fn may_ask(mode: &str, tool: &str) -> bool {
    match mode {
        "auto" | "dontAsk" | "bypassPermissions" => false,
        "acceptEdits" => !matches!(tool, "Edit" | "MultiEdit" | "Write" | "NotebookEdit"),
        _ => true,
    }
}

fn key_hash(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// `pid` has a child (other than our own hooks) started after `ts` (ms).
fn started_child(pid: u32, ts: u64) -> bool {
    started(pid, ts, |exe| !exe.eq_ignore_ascii_case("aobs.exe") && !exe.eq_ignore_ascii_case("conhost.exe"))
}

/// What the agent runs a command in (Claude Code: bash for Bash, cmd then
/// powershell for PowerShell).
fn is_shell_exe(exe: &str) -> bool {
    ["bash.exe", "sh.exe", "cmd.exe", "powershell.exe", "pwsh.exe"].iter().any(|s| exe.eq_ignore_ascii_case(s))
}

/// A shell tool: it shows by its process once it runs.
fn is_shell_tool(tool: &str) -> bool {
    matches!(tool, "Bash" | "PowerShell" | "shell" | "exec_command" | "local_shell")
}

fn started(pid: u32, ts: u64, take: impl Fn(&str) -> bool) -> bool {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    processes().iter().filter(|p| p.1 == pid && take(&p.2)).any(|p| unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, p.0) else { return false };
        let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let ok = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok();
        let _ = CloseHandle(h);
        let t = ((c.dwHighDateTime as u64) << 32 | c.dwLowDateTime as u64).saturating_sub(116_444_736_000_000_000) / 10_000;
        ok && t + 500 >= ts
    })
}

/// How often a live question about a command looks whether the command
/// already runs (answered in the agent's window).
const RUN_LOOK: Duration = Duration::from_millis(700);

/// How often the hub looks whether the agents still run and whether the
/// person stopped a turn.
const LIVE_LOOK: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct Hub {
    items: Vec<Item>,
    sessions: HashMap<String, Session>,
    next_id: u64,
    /// The next look at the agents' processes for live command questions.
    run_look: Option<Instant>,
    /// The next look whether the agents still run and turns were stopped.
    live_look: Option<Instant>,
}

fn project_of(cwd: &str) -> String {
    let p = cwd.trim_end_matches(['\\', '/']);
    p.rsplit(['\\', '/']).next().unwrap_or(p).to_string()
}

fn one_line(s: &str, max: usize) -> String {
    let s = s.trim();
    // The first line with words (skip markdown fences, headings' hashes).
    let line = s
        .lines()
        .map(|l| l.trim().trim_start_matches(['#', '>', '*', '-', ' ']).trim())
        .find(|l| !l.is_empty() && !l.starts_with("```"))
        .unwrap_or("");
    let line = line.replace("**", "").replace('`', "");
    if line.chars().count() > max {
        let cut: String = line.chars().take(max - 1).collect();
        format!("{}…", cut.trim_end())
    } else {
        line
    }
}

/// What a tool is about to do, in a few words.
fn tool_what(tool: &str, input: &Value) -> String {
    let s = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let file = |p: String| project_of(&p);
    let what = match tool {
        "Bash" | "PowerShell" | "shell" | "exec_command" | "local_shell" => {
            let c = s("command");
            if c.is_empty() {
                input.get("command").map(|v| v.to_string()).unwrap_or_default()
            } else {
                c
            }
        }
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "Read" => file(s("file_path")),
        "WebFetch" => s("url"),
        "WebSearch" => s("query"),
        // The apps (or the site) it wants.
        t if is_access(t) => match input.get("apps").and_then(Value::as_array) {
            Some(a) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
            None => [s("url"), s("site"), s("domain"), s("reason")].into_iter().find(|v| !v.is_empty()).unwrap_or_default(),
        },
        // Its first question.
        "AskUserQuestion" => input
            .get("questions")
            .and_then(|q| q.get(0))
            .and_then(|q| q.get("question"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        // The plan's first line (its title).
        t if is_plan(t) => s("plan"),
        "apply_patch" => {
            let p = s("patch");
            p.lines()
                .filter_map(|l| l.strip_prefix("*** Update File: ").or(l.strip_prefix("*** Add File: ")).or(l.strip_prefix("*** Delete File: ")))
                .map(|f| project_of(f))
                .collect::<Vec<_>>()
                .join(", ")
        }
        _ => {
            let d = s("description");
            if d.is_empty() {
                s("command")
            } else {
                d
            }
        }
    };
    one_line(&what, 120)
}

/// The agent asks the user something with choices (not a permission).
pub fn is_question(tool: &str) -> bool {
    matches!(tool, "AskUserQuestion" | "request_user_input")
}

/// The agent shows its plan for approval: the app's own dialog picks how
/// to go on (and with which permission mode), a yes from the notch can't.
pub fn is_plan(tool: &str) -> bool {
    tool == "ExitPlanMode"
}

/// A request for access to apps or sites, or for the whole screen
/// (computer use, the browser): the
/// person picks what to grant in the app's own dialog, which shows only
/// once the call goes on. A yes from the notch would answer the call, not
/// that dialog.
pub fn is_access(tool: &str) -> bool {
    tool.starts_with("mcp__") && tool.rsplit("__").next().is_some_and(|t| t.ends_with("request_access") || t.ends_with("request_full_control"))
}

/// Answered in the agent's own window only (the notch calls there).
fn window_only(tool: &str) -> bool {
    is_question(tool) || is_access(tool) || is_plan(tool)
}

/// A tool's name for people.
pub fn tool_word(tool: &str) -> String {
    match tool {
        t if is_question(t) => crate::i18n::tr("Вопрос").into(),
        t if is_access(t) => crate::i18n::tr("Доступ").into(),
        t if is_plan(t) => crate::i18n::tr("План").into(),
        "Bash" | "PowerShell" | "shell" | "exec_command" | "local_shell" => crate::i18n::tr("Команда").into(),
        "Edit" | "MultiEdit" | "apply_patch" | "NotebookEdit" => crate::i18n::tr("Правка").into(),
        "Write" => crate::i18n::tr("Новый файл").into(),
        "Read" => crate::i18n::tr("Чтение").into(),
        "WebFetch" | "WebSearch" => crate::i18n::tr("Интернет").into(),
        t if t.starts_with("mcp__") => t.rsplit("__").next().unwrap_or(t).replace('_', " "),
        t => t.to_string(),
    }
}

impl Hub {
    fn add(&mut self, agent: Agent, project: String, session: String, kind: Kind, hwnd: isize) -> &mut Item {
        self.next_id += 1;
        let (app, host) = self.sessions.get(&session).map_or_else(Default::default, |x| (x.app.clone(), x.host.clone()));
        self.items.push(Item {
            id: self.next_id,
            agent,
            app,
            project,
            session,
            host,
            kind,
            at: Instant::now(),
            hwnd,
            reply: None,
            token: 0,
            deadline: None,
            tool_key: String::new(),
            shell_ts: None,
        });
        self.items.last_mut().unwrap()
    }

    /// Questions of this session that the agent settled elsewhere leave
    /// (`key`: only the one about this tool call).
    fn settle(&mut self, session: &str, key: Option<&str>) {
        self.items.retain_mut(|i| {
            let hit = i.session == session && matches!(i.kind, Kind::Ask { .. }) && key.is_none_or(|k| i.tool_key == k);
            if hit {
                if let Some(r) = i.reply.take() {
                    let _ = r.send(None);
                }
            }
            !hit
        });
    }

    /// Tool calls of this session that are done (or all of them).
    fn unpend(&mut self, session: &str, key: Option<&str>) {
        if let Some(x) = self.sessions.get_mut(session) {
            x.pending.retain(|p| key.is_some_and(|k| p.key != k));
        }
    }

    /// Tool calls that haven't started in time wait for the person: they
    /// show as a question to answer in the agent's window.
    fn guess(&mut self, now: Instant) -> bool {
        let mut found: Vec<(String, Pending)> = Vec::new();
        for (sid, x) in self.sessions.iter_mut() {
            let pid = x.pid;
            let mut k = 0;
            while k < x.pending.len() {
                let p = &x.pending[k];
                if p.due.is_none_or(|d| now < d) {
                    k += 1;
                    continue;
                }
                let p = x.pending.remove(k);
                // A shell command shows by its process; unsure without one.
                let waits = if p.shell { pid != 0 && !started_child(pid, p.ts) } else { true };
                if waits {
                    found.push((sid.clone(), p));
                }
            }
        }
        let changed = !found.is_empty();
        for (sid, p) in found {
            let Some(x) = self.sessions.get(&sid) else { continue };
            let (agent, project, hwnd) = (x.agent, x.project.clone(), x.hwnd);
            if self.items.iter().any(|i| i.session == sid && i.tool_key == p.key) {
                continue;
            }
            let it = self.add(agent, project, sid, Kind::Ask { tool: p.tool, what: p.what, live: false }, hwnd);
            it.tool_key = p.key;
        }
        changed
    }

    /// Take in what came over the pipe. Returns true if anything changed.
    pub fn poll(&mut self, cfg: &crate::config::AgentsCfg) -> bool {
        let got: Vec<Incoming> = std::mem::take(&mut *QUEUE.lock().unwrap());
        let changed = !got.is_empty();
        for inc in got {
            self.take(inc, cfg);
        }
        changed | self.expire(cfg)
    }

    fn take(&mut self, inc: Incoming, cfg: &crate::config::AgentsCfg) {
        let m = &inc.msg;
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let agent = Agent::parse(&s(m, "agent"));
        let ts = m.get("ts").and_then(Value::as_u64).unwrap_or(0);
        let hwnd = m.get("hwnd").and_then(Value::as_i64).unwrap_or(0) as isize;
        let host = Some(s(m, "host")).filter(|h| valid_host(h)).unwrap_or_default();
        let app = s(m, "app").chars().take(24).collect::<String>();
        match s(m, "kind").as_str() {
            "say" => {
                let project = project_of(&s(m, "cwd"));
                let kind = Kind::Say { title: one_line(&s(m, "title"), 60), text: one_line(&s(m, "text"), 160) };
                let session = format!("say:{}", agent.id());
                // The session it came from knows its window (by the app's
                // session, else the same project).
                let known = self
                    .sessions
                    .values()
                    .find(|x| !host.is_empty() && x.host == host)
                    .or_else(|| self.sessions.values().find(|x| x.agent == agent && x.project == project && x.hwnd != 0));
                let hwnd = if hwnd != 0 { hwnd } else { known.map_or(0, |x| x.hwnd) };
                let it = self.add(agent, project, session, kind, hwnd);
                it.host = host;
                it.app = app;
            }
            "gone" => {
                // A waiting hook hung up (stopped by the agent, or its own
                // timeout): nobody waits for the answer here any more.
                for i in self.items.iter_mut().filter(|i| i.token == inc.token) {
                    if let Kind::Ask { live, .. } = &mut i.kind {
                        *live = false;
                    }
                    i.reply = None;
                    i.deadline = None;
                }
            }
            "hook" => {
                if !cfg.listens(agent) {
                    // Switched off: the agent asks in its own window.
                    crate::applog::line(&format!("agents: {} switched off, event ignored", agent.id()));
                    if let Some(r) = inc.reply {
                        let _ = r.send(None);
                    }
                    return;
                }
                let h = m.get("hook").cloned().unwrap_or(Value::Null);
                let ev = s(&h, "hook_event_name");
                // Turn and session events (not every tool call): enough to
                // tell afterwards whether an agent's hooks reach aobs.
                if !matches!(ev.as_str(), "PreToolUse" | "PostToolUse" | "PostToolUseFailure") {
                    let bare = if s(&h, "transcript_path").is_empty() { " (no transcript)" } else { "" };
                    crate::applog::line(&format!("agents: {} {ev}{bare}", agent.id()));
                }
                let sid = format!("{}:{}", agent.id(), s(&h, "session_id"));
                let project = project_of(&s(&h, "cwd"));
                let pid = m.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32;
                let now = Instant::now();
                let sess = self.sessions.entry(sid.clone()).or_insert_with(|| Session::new(agent, app.clone(), project.clone(), host.clone()));
                sess.last_seen = now;
                sess.last_ts = sess.last_ts.max(ts);
                let tp = s(&h, "transcript_path");
                if !tp.is_empty() {
                    sess.transcript = tp;
                }
                sess.helper = agent == Agent::Codex && sess.transcript.is_empty();
                let helper = sess.helper;
                if !project.is_empty() {
                    sess.project = project.clone();
                }
                if hwnd != 0 {
                    sess.hwnd = hwnd;
                }
                if pid != 0 && pid != sess.pid {
                    sess.pid = pid;
                    sess.born = agent_born(pid);
                }
                let title = one_line(&s(m, "title"), 48);
                if !title.is_empty() {
                    sess.title = title;
                }
                if !host.is_empty() {
                    sess.host = host.clone();
                    sess.app = app.clone();
                }
                let hwnd = sess.hwnd;
                let stopped_ts = sess.stopped_ts;
                let work = |on: bool, sessions: &mut HashMap<String, Session>| {
                    if let Some(x) = sessions.get_mut(&sid) {
                        if on {
                            if ts >= x.stopped_ts && x.working.is_none() {
                                x.working = Some(now);
                                x.read_to = file_len(&x.transcript);
                            }
                        } else {
                            x.working = None;
                            x.stopped_ts = x.stopped_ts.max(ts);
                        }
                    }
                };
                let key = format!("{}|{}", s(&h, "tool_name"), h.get("tool_input").map(|v| v.to_string()).unwrap_or_default());
                match ev.as_str() {
                    "UserPromptSubmit" => {
                        // The user is back at the agent: what it said before is read.
                        self.settle(&sid, None);
                        self.unpend(&sid, None);
                        self.items.retain(|i| !(i.session == sid && matches!(i.kind, Kind::Done { .. })));
                        work(true, &mut self.sessions);
                    }
                    "PreToolUse" | "SubagentStart" => {
                        if ts >= stopped_ts {
                            work(true, &mut self.sessions);
                            let tool = s(&h, "tool_name");
                            let mode = s(&h, "permission_mode");
                            // Codex tells every question by PermissionRequest,
                            // and its commands aren't children of the process we
                            // see: a guess there only cries wolf.
                            let guessed = guess_after(&tool).filter(|_| agent != Agent::Codex && may_ask(&mode, &tool));
                            if let (false, Some(x)) = (tool.is_empty(), self.sessions.get_mut(&sid)) {
                                let ended = x.finished.iter().any(|(k, t)| *k == key && *t >= ts);
                                if !ended && !x.pending.iter().any(|p| p.key == key) {
                                    let what = tool_what(&tool, h.get("tool_input").unwrap_or(&Value::Null));
                                    // The hook came a moment after the call: count from its time.
                                    let late = Duration::from_millis(now_ms().saturating_sub(ts).min(5_000));
                                    let due = guessed.map(|(after, _)| (now + Duration::from_secs_f32(after)).checked_sub(late).unwrap_or(now));
                                    let shell = guessed.is_some_and(|g| g.1);
                                    x.pending.push(Pending { key: key.clone(), tool, what, ts, due, shell });
                                }
                            }
                        }
                    }
                    "PostToolUse" | "PostToolUseFailure" | "PermissionDenied" => {
                        self.settle(&sid, Some(&key));
                        self.unpend(&sid, Some(&key));
                        if let Some(x) = self.sessions.get_mut(&sid) {
                            x.finished.push((key.clone(), ts));
                            let extra = x.finished.len().saturating_sub(32);
                            x.finished.drain(..extra);
                        }
                        if ts >= stopped_ts {
                            work(true, &mut self.sessions);
                        }
                    }
                    "PermissionRequest" => {
                        // Two hooks for one call (a parallel duplicate): the newer wins.
                        self.settle(&sid, Some(&key));
                        self.unpend(&sid, Some(&key));
                        let tool = s(&h, "tool_name");
                        let what = tool_what(&tool, h.get("tool_input").unwrap_or(&Value::Null));
                        // Codex gives this hook the call's input a little
                        // differently than PreToolUse (so another key): a
                        // guess for the same tool and text is this question.
                        let same = |t: &str, w: &str| t == tool && w == what;
                        self.items.retain(|i| !(i.session == sid && matches!(&i.kind, Kind::Ask { tool: t, what: w, live: false } if same(t, w))));
                        if let Some(x) = self.sessions.get_mut(&sid) {
                            x.pending.retain(|p| !same(&p.tool, &p.what));
                        }
                        if agent == Agent::Codex && codex_reviews_itself() {
                            // Codex's own reviewer decides, not the person.
                            crate::applog::line(&format!("agents: codex reviews {tool} itself"));
                            if let Some(r) = inc.reply {
                                let _ = r.send(None);
                            }
                            work(true, &mut self.sessions);
                            return;
                        }
                        crate::applog::line(&format!("agents: {} asks for {tool}", agent.id()));
                        // A question with choices or a request for access isn't
                        // a yes/no: it's answered in the agent's window (the
                        // notch only calls).
                        let live = cfg.answer && inc.reply.is_some() && !window_only(&tool);
                        let wait = Duration::from_secs_f32(cfg.wait.clamp(10.0, 590.0));
                        let reply = inc.reply;
                        let shell = is_shell_tool(&tool);
                        let it = self.add(agent, project, sid.clone(), Kind::Ask { tool, what, live }, hwnd);
                        it.tool_key = key;
                        it.token = inc.token;
                        if live {
                            it.reply = reply;
                            it.deadline = Some(now + wait);
                            it.shell_ts = shell.then_some(ts);
                        } else if let Some(r) = reply {
                            let _ = r.send(None);
                        }
                        work(true, &mut self.sessions);
                    }
                    "Notification" => {
                        let t = s(&h, "notification_type");
                        if t == "permission_prompt" && !self.items.iter().any(|i| i.session == sid && matches!(i.kind, Kind::Ask { .. })) {
                            // The agent really asks (the window's dialog is up):
                            // its newest unfinished call is the question.
                            let p = self.sessions.get_mut(&sid).and_then(|x| {
                                let k = (0..x.pending.len()).max_by_key(|&k| x.pending[k].ts)?;
                                Some(x.pending.remove(k))
                            });
                            if let Some(p) = p {
                                let it = self.add(agent, project.clone(), sid.clone(), Kind::Ask { tool: p.tool, what: p.what, live: false }, hwnd);
                                it.tool_key = p.key;
                            }
                        }
                        let shown = matches!(
                            t.as_str(),
                            "elicitation_dialog" | "elicitation_url_dialog" | "agent_needs_input" | "auth_storage_failure"
                        );
                        if shown {
                            let text = one_line(&s(&h, "message"), 160);
                            if !text.is_empty() {
                                let title = one_line(&s(&h, "title"), 60);
                                self.add(agent, project, sid.clone(), Kind::Say { title, text }, hwnd);
                            }
                        }
                    }
                    "Stop" | "StopFailure" => {
                        if !s(&h, "agent_id").is_empty() {
                            return; // a subagent's turn inside the main one
                        }
                        self.settle(&sid, None);
                        self.unpend(&sid, None);
                        work(false, &mut self.sessions);
                        // Ours stay in Russian here: the notch translates them as it draws.
                        let text = if ev == "StopFailure" {
                            "Остановился с ошибкой".to_string()
                        } else {
                            let t = one_line(&s(&h, "last_assistant_message"), 160);
                            if t.is_empty() {
                                "Готово".into()
                            } else {
                                t
                            }
                        };
                        // One "done" per session: the newest.
                        self.items.retain(|i| !(i.session == sid && matches!(i.kind, Kind::Done { .. })));
                        if helper {
                            return;
                        }
                        self.add(agent, project, sid.clone(), Kind::Done { text }, hwnd);
                    }
                    "SessionEnd" => {
                        self.settle(&sid, None);
                        self.sessions.remove(&sid);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Questions past their time go back to the agent's window; old
    /// things leave. Returns true if anything changed.
    fn expire(&mut self, _cfg: &crate::config::AgentsCfg) -> bool {
        let now = Instant::now();
        let mut changed = self.guess(now);
        changed |= self.answered_elsewhere(now);
        changed |= self.look_alive(now);
        for i in self.items.iter_mut() {
            if let Kind::Ask { live, .. } = &mut i.kind {
                if *live && i.deadline.is_some_and(|d| now >= d) {
                    *live = false;
                    i.deadline = None;
                    if let Some(r) = i.reply.take() {
                        let _ = r.send(None);
                    }
                    changed = true;
                }
            }
        }
        let n = self.items.len();
        self.items.retain(|i| now - i.at < KEEP_UNREAD);
        changed |= n != self.items.len();
        for x in self.sessions.values_mut() {
            if x.working.is_some() && now - x.last_seen > WORK_STALE {
                x.working = None;
                changed = true;
            }
        }
        let n = self.sessions.len();
        self.sessions.retain(|_, x| now - x.last_seen < Duration::from_secs(24 * 3600));
        changed | (n != self.sessions.len())
    }

    /// Sessions whose agent process is gone end (with all they show), and
    /// turns the person stopped stop working. Returns true if any did.
    fn look_alive(&mut self, now: Instant) -> bool {
        if self.sessions.is_empty() || self.live_look.is_some_and(|t| now < t) {
            return false;
        }
        self.live_look = Some(now + LIVE_LOOK);
        let mut dead = Vec::new();
        let mut stopped = Vec::new();
        for (sid, x) in self.sessions.iter_mut() {
            if x.born != 0 && born_ms(x.pid) != Some(x.born) {
                dead.push(sid.clone());
                continue;
            }
            if x.working.is_none() {
                continue;
            }
            let Some(from) = x.read_to else {
                x.read_to = file_len(&x.transcript);
                continue;
            };
            let (mark, to) = read_stops(&x.transcript, from);
            x.read_to = Some(to);
            let Some(mark) = mark else { continue };
            // A newer turn already began after the stop: it stays.
            let at = if mark == 0 { now_ms() } else { mark };
            if x.last_ts <= at {
                x.working = None;
                x.stopped_ts = x.stopped_ts.max(at);
                stopped.push(sid.clone());
            }
        }
        for sid in &stopped {
            crate::applog::line(&format!("agents: {} stopped by the user", sid.split(':').next().unwrap_or("")));
            self.settle(sid, None);
            self.unpend(sid, None);
        }
        for sid in &dead {
            crate::applog::line(&format!("agents: {} closed", sid.split(':').next().unwrap_or("")));
            self.sessions.remove(sid);
            self.items.retain_mut(|i| {
                let hit = i.session == *sid;
                if hit {
                    if let Some(r) = i.reply.take() {
                        let _ = r.send(None);
                    }
                }
                !hit
            });
        }
        !stopped.is_empty() || !dead.is_empty()
    }

    /// Live questions about a command the person already answered in the
    /// agent's window (the command runs) leave the notch. Returns true if
    /// any did.
    fn answered_elsewhere(&mut self, now: Instant) -> bool {
        if !self.items.iter().any(|i| i.shell_ts.is_some() && i.reply.is_some()) {
            self.run_look = None;
            return false;
        }
        if self.run_look.is_some_and(|t| now < t) {
            return false;
        }
        self.run_look = Some(now + RUN_LOOK);
        let sessions = &self.sessions;
        let ran: Vec<u64> = self
            .items
            .iter()
            .filter(|i| i.reply.is_some())
            .filter_map(|i| {
                let ts = i.shell_ts?;
                let pid = sessions.get(&i.session).map_or(0, |x| x.pid);
                // Hooks of the same moment may start shells too: a second
                // later only the person's answer could.
                (pid != 0 && started(pid, ts + 1_000, is_shell_exe)).then_some(i.id)
            })
            .collect();
        for id in &ran {
            if let Some(p) = self.items.iter().position(|i| i.id == *id) {
                let mut it = self.items.remove(p);
                if let Some(r) = it.reply.take() {
                    let _ = r.send(None);
                }
                crate::applog::line(&format!("agents: {} answered in its window", it.agent.id()));
            }
        }
        !ran.is_empty()
    }

    /// When the hub next needs a look (a question's time running out, a
    /// command question's next look at the processes).
    pub fn wake_at(&self) -> Option<Instant> {
        let pend = self.sessions.values().flat_map(|x| x.pending.iter().filter_map(|p| p.due));
        let live = self.live_look.filter(|_| !self.sessions.is_empty());
        self.items.iter().filter_map(|i| i.deadline).chain(pend).chain(self.run_look).chain(live).min()
    }

    pub fn view(&self) -> View {
        let now = Instant::now();
        let mut items: Vec<ItemView> = self
            .items
            .iter()
            .map(|i| ItemView {
                id: i.id,
                agent: i.agent,
                app: i.app.clone(),
                project: i.project.clone(),
                title: self.sessions.get(&i.session).map(|x| x.title.clone()).unwrap_or_default(),
                kind: i.kind.clone(),
                age: (now - i.at).as_secs_f32(),
                left: match (i.deadline, &i.kind) {
                    (Some(d), Kind::Ask { live: true, .. }) => {
                        let total = (d - i.at).as_secs_f32().max(0.1);
                        (d.saturating_duration_since(now).as_secs_f32() / total).clamp(0.0, 1.0)
                    }
                    _ => 0.0,
                },
            })
            .collect();
        let rank = |k: &Kind| match k {
            Kind::Ask { live: true, .. } => 0,
            Kind::Ask { .. } => 1,
            _ => 2,
        };
        items.sort_by(|a, b| rank(&a.kind).cmp(&rank(&b.kind)).then(b.id.cmp(&a.id)));
        let mut working: Vec<Working> = self
            .sessions
            .iter()
            .filter(|(_, x)| !x.helper)
            .filter_map(|(sid, x)| {
                x.working.map(|t| Working { key: key_hash(sid), agent: x.agent, app: x.app.clone(), project: x.project.clone(), title: x.title.clone(), secs: (now - t).as_secs_f32() })
            })
            .collect();
        working.sort_by(|a, b| b.secs.total_cmp(&a.secs));
        View { items, working }
    }

    /// The user answered a question in the notch.
    pub fn answer(&mut self, id: u64, allow: bool) {
        if let Some(p) = self.items.iter().position(|i| i.id == id) {
            let mut it = self.items.remove(p);
            if let Some(r) = it.reply.take() {
                let _ = r.send(Some(allow));
            }
            crate::applog::line(&format!("agents: {} {} in the notch", it.agent.id(), if allow { "allowed" } else { "denied" }));
        }
    }

    /// Bring the agent's window up (a click on its line); the line leaves
    /// unless it's a question still waiting.
    pub fn focus(&mut self, id: u64) {
        let Some(p) = self.items.iter().position(|i| i.id == id) else { return };
        let (hwnd, host) = (self.items[p].hwnd, self.items[p].host.clone());
        // An unanswered guess stays until the call goes on.
        if !matches!(self.items[p].kind, Kind::Ask { .. }) {
            self.items.remove(p);
        }
        open(hwnd, &host);
    }

    /// A click on a working session's line.
    pub fn focus_work(&mut self, key: u64) {
        if let Some(x) = self.sessions.iter().find(|(sid, _)| key_hash(sid) == key).map(|(_, x)| x) {
            open(x.hwnd, &x.host);
        }
    }

    /// The user looked at the list: what was read leaves.
    pub fn seen(&mut self, ids: &[u64]) {
        self.items.retain(|i| matches!(i.kind, Kind::Ask { live: true, .. }) || !ids.contains(&i.id));
    }

    /// Debug (`--render-agents`): a made-up list.
    pub fn demo(&mut self) {
        let a = self.add(Agent::Claude, "aobs".into(), "c:1".into(), Kind::Ask { tool: "Bash".into(), what: "cargo build --release".into(), live: true }, 0);
        a.deadline = Some(Instant::now() + Duration::from_secs(40));
        let (tx, rx) = mpsc::channel();
        a.reply = Some(tx);
        std::mem::forget(rx);
        self.add(Agent::Codex, "site".into(), "x:2".into(), Kind::Done { text: crate::i18n::tr("Сделал форму входа, тесты проходят").into() }, 0);
        self.add(Agent::Claude, "notes".into(), "say:claude".into(), Kind::Say { title: String::new(), text: crate::i18n::tr("Глянь на экран: открыл окно настроек").into() }, 0).app = "Personal".into();
        let now = Instant::now();
        self.sessions.insert(
            "c:1".into(),
            Session { working: Some(now - Duration::from_secs(95)), ..Session::new(Agent::Claude, String::new(), "aobs".into(), String::new()) },
        );
        self.sessions.insert(
            "c:3".into(),
            Session { working: Some(now - Duration::from_secs(12)), ..Session::new(Agent::Claude, "Personal".into(), "notes".into(), String::new()) },
        );
        self.sessions.insert(
            "x:4".into(),
            Session { working: Some(now - Duration::from_secs(41)), ..Session::new(Agent::Codex, String::new(), "site".into(), String::new()) },
        );
    }
}

// ---------------------------------------------------------------- open --

/// Bring the agent's window up; in the Claude app, on that very session
/// (the app's own link, handed to the instance that owns the window, so a
/// clone gets it too).
fn open(hwnd: isize, host: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, SetForegroundWindow, ShowWindow, ASFW_ANY, SW_RESTORE};
    if hwnd == 0 || !crate::win::is_window(hwnd) {
        return;
    }
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if crate::win::is_iconic(hwnd) {
            let _ = ShowWindow(crate::win::h(hwnd), SW_RESTORE);
        }
        let _ = SetForegroundWindow(crate::win::h(hwnd));
    }
    if !valid_host(host) {
        return;
    }
    let Some(args) = command_line(crate::win::window_pid(hwnd)).map(|c| split_args(&c)) else { return };
    let Some(exe) = args.first().filter(|e| e.to_ascii_lowercase().ends_with(".exe")) else { return };
    let link = format!("claude://claude.ai/epitaxy/{host}");
    let data_dir = args.iter().find(|a| a.starts_with("--user-data-dir=")).cloned();
    // The link never goes through Windows: claude:// may belong to a profile
    // picker there, and it would ask again for a window we already know.
    let mut cmd = if exe.to_ascii_lowercase().contains(r"\windowsapps\") {
        // The Store app's exe can't be started by its path (access denied);
        // its execution alias can. Without a data dir it would land in the
        // default profile, so name the default one too.
        let alias = std::env::var_os("LOCALAPPDATA").map(|l| std::path::PathBuf::from(l).join(r"Microsoft\WindowsApps\claude-desktop.exe"));
        let mut cmd = std::process::Command::new(alias.filter(|a| a.exists()).unwrap_or_else(|| exe.into()));
        match data_dir {
            Some(d) => cmd.arg(d),
            None => match std::env::var_os("APPDATA") {
                Some(a) => cmd.arg(format!("--user-data-dir={}", std::path::Path::new(&a).join("Claude").display())),
                None => &mut cmd,
            },
        };
        cmd
    } else {
        let mut cmd = std::process::Command::new(exe);
        if let Some(d) = data_dir {
            cmd.arg(d);
        }
        cmd
    };
    cmd.arg(&link);
    if crate::admin::elevated() {
        // Claude mustn't start as admin with us: through Explorer's rights.
        let mut parts = vec![cmd.get_program().to_string_lossy().into_owned()];
        parts.extend(cmd.get_args().map(|a| a.to_string_lossy().into_owned()));
        if !crate::admin::spawn_plain(&crate::admin::command_line(&parts), None) {
            crate::applog::line("agents: session link not opened plain, handed to Windows");
            crate::actions::shell_open(&link);
        }
        return;
    }
    if let Err(e) = cmd.spawn() {
        crate::applog::line(&format!("agents: session link not opened ({e}), handed to Windows"));
        crate::actions::shell_open(&link);
    }
}

/// Another process's command line.
fn command_line(pid: u32) -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    #[link(name = "ntdll")]
    extern "system" {
        fn NtQueryInformationProcess(h: *mut std::ffi::c_void, class: u32, buf: *mut std::ffi::c_void, len: u32, ret: *mut u32) -> i32;
    }
    const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
    let mut buf = vec![0u64; 8 * 1024];
    let mut ret = 0u32;
    let st = unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let st = NtQueryInformationProcess(h.0, PROCESS_COMMAND_LINE_INFORMATION, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut ret);
        let _ = CloseHandle(h);
        st
    };
    if st < 0 {
        return None;
    }
    // UNICODE_STRING: length in bytes, max length, (padding), pointer into `buf`.
    let len = (buf[0] & 0xffff) as usize / 2;
    let ptr = buf[1] as usize as *const u16;
    let start = buf.as_ptr() as usize;
    let end = start + buf.len() * 8;
    if ptr.is_null() || (ptr as usize) < start || ptr as usize + len * 2 > end {
        return None;
    }
    Some(String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) }))
}

/// A command line's arguments (quotes taken off).
fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut any) = (false, false);
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

// --------------------------------------------------------------- hooks --

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

fn claude_settings() -> Option<PathBuf> {
    let d = home()?.join(".claude");
    d.is_dir().then(|| d.join("settings.json"))
}

fn codex_hooks() -> Option<PathBuf> {
    let d = std::env::var_os("CODEX_HOME").map(PathBuf::from).or_else(|| home().map(|h| h.join(".codex")))?;
    d.is_dir().then(|| d.join("hooks.json"))
}

/// Our exe, without spaces if Windows keeps short names (Codex runs the
/// command through a shell), else quoted.
pub fn hook_exe() -> String {
    let exe = std::env::current_exe().unwrap_or_default();
    let long = exe.to_string_lossy().into_owned();
    let short = short_path(&long);
    if !short.contains(' ') {
        short
    } else {
        format!("\"{long}\"")
    }
}

fn short_path(p: &str) -> String {
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    let mut buf = [0u16; 1024];
    let n = unsafe { GetShortPathNameW(&HSTRING::from(p), Some(&mut buf)) } as usize;
    if n == 0 || n > buf.len() {
        return p.to_string();
    }
    String::from_utf16_lossy(&buf[..n])
}

/// A handler of ours (any aobs path).
fn is_ours(handler: &Value) -> bool {
    let cmd = handler.get("command").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let args = handler.get("args").map(|a| a.to_string()).unwrap_or_default();
    cmd.contains("aobs") && (cmd.contains("--agent") || args.contains("--agent"))
}

/// Take our handlers out of a `hooks` object (empty groups and events too).
fn strip(hooks: &mut serde_json::Map<String, Value>) {
    for groups in hooks.values_mut() {
        if let Some(gs) = groups.as_array_mut() {
            for g in gs.iter_mut() {
                if let Some(hs) = g.get_mut("hooks").and_then(Value::as_array_mut) {
                    hs.retain(|h| !is_ours(h));
                }
            }
            gs.retain(|g| g.get("hooks").and_then(Value::as_array).is_none_or(|h| !h.is_empty()));
        }
    }
    hooks.retain(|_, v| v.as_array().is_none_or(|a| !a.is_empty()));
}

fn has_ours(root: &Value) -> bool {
    let Some(hooks) = root.get("hooks").and_then(Value::as_object) else { return false };
    hooks.values().filter_map(Value::as_array).flatten().filter_map(|g| g.get("hooks").and_then(Value::as_array)).flatten().any(is_ours)
}

/// Our handlers' exe as written (to notice a moved aobs).
fn our_exe(root: &Value) -> Option<String> {
    let hooks = root.get("hooks")?.as_object()?;
    hooks
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|g| g.get("hooks").and_then(Value::as_array))
        .flatten()
        .find(|h| is_ours(h))
        .and_then(|h| h.get("command").and_then(Value::as_str).map(str::to_string))
}

fn read_json(p: &PathBuf) -> Option<Value> {
    match std::fs::read_to_string(p) {
        Ok(s) if s.trim().is_empty() => Some(json!({})),
        Ok(s) => serde_json::from_str(&s).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(json!({})),
        Err(_) => None,
    }
}

fn write_json(p: &PathBuf, v: &Value) -> bool {
    let Ok(s) = serde_json::to_string_pretty(v) else { return false };
    if p.exists() {
        let _ = std::fs::copy(p, p.with_extension("json.aobs-backup"));
    }
    let tmp = p.with_extension("json.aobs-tmp");
    if std::fs::write(&tmp, s + "\n").is_err() {
        return false;
    }
    std::fs::rename(&tmp, p).is_ok()
}

/// Hooks in place: None = the agent isn't installed (no config folder).
pub fn installed(agent: Agent) -> Option<bool> {
    let p = match agent {
        Agent::Claude => claude_settings()?,
        Agent::Codex => codex_hooks()?,
        Agent::Other => return None,
    };
    Some(read_json(&p).is_some_and(|v| has_ours(&v)))
}

/// (Claude's hooks, Codex's hooks, Codex waits for the user to approve them).
pub fn hook_states() -> (Option<bool>, Option<bool>, bool) {
    (installed(Agent::Claude), installed(Agent::Codex), codex_unapproved())
}

/// Codex runs a new hook only once the user has approved it ("Review
/// hooks" in the app, `/hooks` in the terminal): our hooks are in, but some
/// event of ours has no approval in its config.toml. A hook changed since
/// (aobs moved) shows as approved here; Codex asks for it again itself.
pub fn codex_unapproved() -> bool {
    let Some(hooks) = codex_hooks() else { return false };
    if installed(Agent::Codex) != Some(true) {
        return false;
    }
    let cfg = std::fs::read_to_string(hooks.with_file_name("config.toml")).unwrap_or_default();
    unapproved_in(&cfg)
}

/// Codex hands its requests to its own reviewer (`approvals_reviewer`
/// other than "user", e.g. "guardian_subagent"): nobody has to answer.
fn codex_reviews_itself() -> bool {
    #[cfg(test)]
    return tests::AUTO_REVIEW.with(|a| a.get());
    #[allow(unreachable_code)]
    let Some(hooks) = codex_hooks() else { return false };
    auto_reviewer_in(&std::fs::read_to_string(hooks.with_file_name("config.toml")).unwrap_or_default())
}

/// The top-level `approvals_reviewer`, or the active profile's.
fn auto_reviewer_in(cfg: &str) -> bool {
    let value = |l: &str, key: &str| -> Option<String> {
        let (k, v) = l.split_once('=')?;
        (k.trim().trim_matches('"') == key).then(|| v.split('#').next().unwrap_or("").trim().trim_matches(['"', '\'']).to_string())
    };
    let (mut table, mut profile, mut top) = (String::new(), None, None);
    let mut per: HashMap<String, String> = HashMap::new();
    for l in cfg.lines().map(str::trim) {
        if l.starts_with('[') {
            table = l.trim_matches(['[', ']']).replace(['"', '\''], "");
            continue;
        }
        if table.is_empty() {
            profile = value(l, "profile").or(profile);
            top = value(l, "approvals_reviewer").or(top);
        } else if let (Some(p), Some(v)) = (table.strip_prefix("profiles."), value(l, "approvals_reviewer")) {
            per.insert(p.to_string(), v);
        }
    }
    let r = profile.and_then(|p| per.remove(&p)).or(top);
    r.is_some_and(|r| !r.is_empty() && r != "user")
}

/// Approvals live under `hooks.state.'<…>\hooks.json:<event>:<group>:<n>'`.
fn unapproved_in(cfg: &str) -> bool {
    events(Agent::Codex).iter().any(|(ev, ..)| !cfg.contains(&format!("hooks.json:{}:", snake(ev))))
}

/// PreToolUse → pre_tool_use.
fn snake(ev: &str) -> String {
    let mut s = String::new();
    for (i, c) in ev.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            s.push('_');
        }
        s.push(c.to_ascii_lowercase());
    }
    s
}

fn handler(agent: Agent, sync: bool, timeout: u32) -> Value {
    let mut h = match agent {
        // Exec form: no shell, so the path may have spaces.
        Agent::Claude => json!({
            "type": "command",
            "command": std::env::current_exe().unwrap_or_default().to_string_lossy(),
            "args": ["--agent", "claude"],
        }),
        _ => json!({ "type": "command", "command": format!("{} --agent codex", hook_exe()) }),
    };
    h["timeout"] = json!(timeout);
    if !sync {
        h["async"] = json!(true);
    }
    h
}

/// Our hooks: (event, matcher, waits for the answer, timeout s).
fn events(agent: Agent) -> Vec<(&'static str, bool, bool, u32)> {
    let all = [
        ("SessionStart", false, true, 10),
        ("UserPromptSubmit", false, false, 10),
        ("PreToolUse", true, false, 10),
        ("PostToolUse", true, false, 10),
        // A call that failed or was refused ends here, not in PostToolUse:
        // without them it stays "not started" and passes for a question.
        ("PostToolUseFailure", true, false, 10),
        ("PermissionDenied", true, false, 10),
        ("PermissionRequest", true, true, 600),
        ("Notification", false, false, 10),
        ("Stop", false, false, 10),
        ("SessionEnd", false, false, 5),
    ];
    let claude_only = ["Notification", "PostToolUseFailure", "PermissionDenied"];
    all.into_iter().filter(|e| agent == Agent::Claude || !claude_only.contains(&e.0)).collect()
}

/// Events that carry our handler.
fn our_events(root: &Value) -> HashSet<String> {
    let Some(hooks) = root.get("hooks").and_then(Value::as_object) else { return HashSet::new() };
    hooks
        .iter()
        .filter(|(_, gs)| gs.as_array().into_iter().flatten().filter_map(|g| g.get("hooks").and_then(Value::as_array)).flatten().any(is_ours))
        .map(|(ev, _)| ev.clone())
        .collect()
}

/// Put our hooks in (or take them out).
pub fn set_installed(agent: Agent, on: bool) -> bool {
    let p = match agent {
        Agent::Claude => claude_settings(),
        Agent::Codex => codex_hooks(),
        Agent::Other => None,
    };
    let Some(p) = p else { return false };
    let Some(mut root) = read_json(&p) else {
        crate::applog::line(&format!("agents: {} doesn't read, not touched", p.display()));
        return false;
    };
    if !root.is_object() {
        return false;
    }
    if root.get("hooks").is_none_or(|h| !h.is_object()) {
        root["hooks"] = json!({});
    }
    let hooks = root["hooks"].as_object_mut().unwrap();
    strip(hooks);
    if on {
        for (ev, matcher, sync, timeout) in events(agent) {
            let mut g = json!({ "hooks": [handler(agent, sync, timeout)] });
            if matcher {
                g["matcher"] = json!("*");
            }
            let list = hooks.entry(ev.to_string()).or_insert_with(|| json!([]));
            if let Some(a) = list.as_array_mut() {
                a.push(g);
            }
        }
    }
    if hooks.is_empty() {
        root.as_object_mut().unwrap().remove("hooks");
    }
    let ok = write_json(&p, &root);
    crate::applog::line(&format!("agents: {} hooks {} ({})", agent.id(), if on { "on" } else { "off" }, if ok { "ok" } else { "failed" }));
    ok
}

/// At start: hooks written by an aobs at another path point at it again.
pub fn repoint() {
    for agent in [Agent::Claude, Agent::Codex] {
        let p = match agent {
            Agent::Claude => claude_settings(),
            _ => codex_hooks(),
        };
        let Some(v) = p.as_ref().and_then(read_json) else { continue };
        let Some(cmd) = our_exe(&v) else { continue };
        let want = handler(agent, true, 1)["command"].as_str().unwrap_or("").to_string();
        // Moved, or written by an aobs with fewer events.
        let have = our_events(&v);
        if cmd != want || events(agent).iter().any(|e| !have.contains(e.0)) {
            set_installed(agent, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Codex's own reviewer is on (the real config.toml stays out of tests).
        pub static AUTO_REVIEW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[test]
    fn strip_keeps_others() {
        let mut v = json!({"hooks": {
            "Stop": [
                {"hooks": [{"type": "command", "command": "C:\\x\\aobs.exe", "args": ["--agent", "claude"]}]},
                {"hooks": [{"type": "command", "command": "say done"}]}
            ],
            "PreToolUse": [{"matcher": "*", "hooks": [{"type": "command", "command": "C:\\X\\AOBS~1.EXE --agent codex"}]}]
        }});
        strip(v["hooks"].as_object_mut().unwrap());
        assert_eq!(v, json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "say done"}]}]}}));
    }

    #[test]
    fn first_line() {
        assert_eq!(one_line("\n## Готово\n\nвсё", 50), "Готово"); // no-i18n
        assert_eq!(one_line("```rust\nfn x\n```", 50), "fn x");
        assert_eq!(one_line("abcdef", 4), "abc…");
    }

    /// A failed edit, or an end that came before its announcement, is no
    /// question once the guess's time is up.
    #[test]
    fn ended_calls_are_not_guessed() {
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let send = |hub: &mut Hub, ev: &str, path: &str, ts: u64| {
            let h = json!({"hook_event_name": ev, "session_id": "g", "cwd": "C:/p/proj",
                "tool_name": "Edit", "tool_input": {"file_path": path}});
            hub.take(Incoming { msg: json!({"kind": "hook", "agent": "claude", "ts": ts, "hook": h}), token: 0, reply: None }, &cfg);
        };
        send(&mut hub, "PreToolUse", "C:/p/a.rs", 10);
        send(&mut hub, "PostToolUseFailure", "C:/p/a.rs", 11);
        send(&mut hub, "PostToolUse", "C:/p/b.rs", 21);
        send(&mut hub, "PreToolUse", "C:/p/b.rs", 20);
        assert!(!hub.guess(Instant::now() + Duration::from_secs(60)));
        assert!(hub.view().items.is_empty());
        // A real stall still shows.
        send(&mut hub, "PreToolUse", "C:/p/c.rs", 30);
        assert!(hub.guess(Instant::now() + Duration::from_secs(60)));
    }

    /// Auto mode: a slow safety check is no question; a real dialog is.
    #[test]
    fn auto_mode_waits_for_the_dialog() {
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let send = |hub: &mut Hub, h: Value| {
            hub.take(Incoming { msg: json!({"kind": "hook", "agent": "claude", "ts": 5, "hook": h}), token: 0, reply: None }, &cfg);
        };
        send(&mut hub, json!({"hook_event_name": "PreToolUse", "session_id": "a", "cwd": "C:/p/proj", "permission_mode": "auto",
            "tool_name": "Bash", "tool_input": {"command": "sed -i x f"}}));
        assert!(!hub.guess(Instant::now() + Duration::from_secs(600)));
        assert!(hub.view().items.is_empty());
        send(&mut hub, json!({"hook_event_name": "Notification", "session_id": "a", "cwd": "C:/p/proj",
            "notification_type": "permission_prompt", "message": "Claude needs your permission"}));
        let v = hub.view();
        assert!(matches!(&v.items[..], [i] if matches!(&i.kind, Kind::Ask { what, live: false, .. } if what == "sed -i x f")));
    }

    /// Codex's own reviewer answers its requests: top level or the profile's.
    #[test]
    fn codex_auto_reviewer() {
        assert!(!auto_reviewer_in("model = \"x\"\n"));
        assert!(!auto_reviewer_in("approvals_reviewer = \"user\"\n"));
        assert!(auto_reviewer_in("approval_policy = \"on-request\"\napprovals_reviewer = \"guardian_subagent\" # auto\n[features]\nx = 1\n"));
        assert!(!auto_reviewer_in("[profiles.a]\napprovals_reviewer = \"guardian_subagent\"\n"));
        let p = "profile = \"a\"\napprovals_reviewer = \"guardian_subagent\"\n[profiles.\"a\"]\napprovals_reviewer = \"user\"\n";
        assert!(!auto_reviewer_in(p));
        assert!(auto_reviewer_in(&p.replace("= \"a\"", "= \"b\"")));
    }

    /// Approved in Codex once every event of ours has an entry.
    #[test]
    fn codex_approval() {
        assert_eq!(snake("PreToolUse"), "pre_tool_use");
        assert_eq!(snake("Stop"), "stop");
        let mut cfg = String::from("model = \"x\"\n");
        assert!(unapproved_in(&cfg));
        for (ev, ..) in events(Agent::Codex) {
            cfg += &format!("[hooks.state.'C:\\Users\\u\\.codex\\hooks.json:{}:0:0']\ntrusted_hash = \"sha256:1\"\n", snake(ev));
        }
        assert!(!unapproved_in(&cfg));
        assert!(unapproved_in(&cfg.replace(":stop:", ":x:")));
    }

    #[test]
    fn claude_gets_failure_hooks() {
        let ev: Vec<_> = events(Agent::Claude).into_iter().map(|e| e.0).collect();
        assert!(ev.contains(&"PostToolUseFailure") && ev.contains(&"PermissionDenied"));
        assert!(!events(Agent::Codex).iter().any(|e| e.0 == "PermissionDenied"));
    }

    /// A question with choices only calls: the hook gets no decision.
    #[test]
    fn choice_question_is_not_a_permission() {
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let (tx, rx) = mpsc::channel();
        let h = json!({"hook_event_name": "PermissionRequest", "session_id": "q", "cwd": "C:/p/proj",
            "tool_name": "AskUserQuestion", "tool_input": {"questions": [{"question": "Кто нажал?"}]}}); // no-i18n
        hub.take(Incoming { msg: json!({"kind": "hook", "agent": "claude", "ts": 1, "hook": h}), token: 3, reply: Some(tx) }, &cfg);
        assert_eq!(rx.recv().unwrap(), None);
        let v = hub.view();
        assert!(!v.asking());
        assert!(matches!(&v.items[0].kind, Kind::Ask { what, live: false, .. } if what == "Кто нажал?")); // no-i18n
    }

    /// A command question answered in the agent's window: once the agent
    /// starts a shell, the question leaves the notch and the hook is let go.
    #[test]
    fn command_answered_in_window_leaves() {
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let (tx, rx) = mpsc::channel();
        let h = json!({"hook_event_name": "PermissionRequest", "session_id": "w", "cwd": "C:/p/proj",
            "tool_name": "Bash", "tool_input": {"command": "cargo test"}});
        // We are the agent here; the question came two seconds ago.
        let msg = json!({"kind": "hook", "agent": "claude", "ts": now_ms() - 2_000, "pid": std::process::id(), "hook": h});
        hub.take(Incoming { msg, token: 5, reply: Some(tx) }, &cfg);
        assert!(hub.view().asking());
        hub.expire(&cfg);
        assert!(hub.view().asking(), "no shell yet");
        let mut child = std::process::Command::new("cmd.exe").args(["/c", "ping -n 3 127.0.0.1 >nul"]).spawn().unwrap();
        hub.run_look = None;
        assert!(hub.expire(&cfg));
        let _ = child.kill();
        assert!(hub.view().items.is_empty());
        assert_eq!(rx.recv().unwrap(), None);
    }

    /// Computer use's request for apps is picked in Claude's own dialog:
    /// the notch only calls there, with the apps it wants.
    #[test]
    fn access_request_goes_to_the_window() {
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let (tx, rx) = mpsc::channel();
        let h = json!({"hook_event_name": "PermissionRequest", "session_id": "cu", "cwd": "C:/p/proj",
            "tool_name": "mcp__computer-use__request_access", "tool_input": {"apps": ["Notepad", "Paint"], "reason": "x"}});
        hub.take(Incoming { msg: json!({"kind": "hook", "agent": "claude", "ts": 1, "hook": h}), token: 4, reply: Some(tx) }, &cfg);
        assert_eq!(rx.recv().unwrap(), None);
        let v = hub.view();
        assert!(!v.asking());
        assert!(matches!(&v.items[0].kind, Kind::Ask { what, live: false, .. } if what == "Notepad, Paint"));
        assert!(is_access("mcp__Claude_Browser__request_access"));
        assert!(is_access("mcp__computer-use__request_full_control"));
        assert!(!is_access("mcp__computer-use__screenshot"));
    }

    /// A plan to approve only calls: it's accepted in Claude's own window.
    #[test]
    fn plan_goes_to_the_window() {
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let (tx, rx) = mpsc::channel();
        let h = json!({"hook_event_name": "PermissionRequest", "session_id": "pl", "cwd": "C:/p/proj",
            "tool_name": "ExitPlanMode", "tool_input": {"plan": "# Fix the notch\n\n1. step"}});
        hub.take(Incoming { msg: json!({"kind": "hook", "agent": "claude", "ts": 1, "hook": h}), token: 6, reply: Some(tx) }, &cfg);
        assert_eq!(rx.recv().unwrap(), None);
        let v = hub.view();
        assert!(!v.asking());
        assert!(matches!(&v.items[0].kind, Kind::Ask { what, live: false, .. } if what == "Fix the notch"));
    }

    /// A question over the real pipe: the hook waits, the notch answers.
    #[test]
    fn pipe_round_trip() {
        std::env::set_var("AOBS_AGENT_PIPE", format!(r"\\.\pipe\aobs-agents-test-{}", std::process::id()));
        start_server(|| {});
        std::thread::sleep(Duration::from_millis(150));
        let ask = json!({"kind": "hook", "agent": "codex", "ts": 1, "hwnd": 0,
            "hook": {"hook_event_name": "PermissionRequest", "session_id": "t", "cwd": r"C:\w\site",
                     "tool_name": "Bash", "tool_input": {"command": "npm test"}}});
        let client = std::thread::spawn(move || exchange(&ask, true));
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let t0 = Instant::now();
        while !hub.view().asking() {
            assert!(t0.elapsed() < Duration::from_secs(5), "question never came");
            hub.poll(&cfg);
            std::thread::sleep(Duration::from_millis(10));
        }
        let v = hub.view();
        assert_eq!(v.items[0].kind, Kind::Ask { tool: "Bash".into(), what: "npm test".into(), live: true });
        assert_eq!(v.items[0].agent, Agent::Codex);
        assert_eq!(v.items[0].project, "site");
        hub.answer(v.items[0].id, false);
        assert_eq!(client.join().unwrap(), Some(false));
        // A plain message needs no answer and arrives too.
        assert_eq!(exchange(&json!({"kind": "say", "agent": "claude", "text": "привет", "cwd": r"C:\p\x"}), false), None); // no-i18n
        let t0 = Instant::now();
        while hub.view().items.is_empty() {
            assert!(t0.elapsed() < Duration::from_secs(5), "message never came");
            hub.poll(&cfg);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(hub.view().items[0].kind, Kind::Say { title: String::new(), text: "привет".into() }); // no-i18n
    }

    /// Hooks go in and out of a settings file, leaving the rest as it was
    /// (key order too).
    #[test]
    fn install_round_trip() {
        let home = std::env::temp_dir().join(format!("aobs-agents-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        let before = "{
  \"model\": \"opus\",
  \"hooks\": {
    \"Stop\": [
      {
        \"hooks\": [
          {
            \"type\": \"command\",
            \"command\": \"say done\"
          }
        ]
      }
    ]
  },
  \"alwaysThinkingEnabled\": true
}
";
        let file = home.join(".claude").join("settings.json");
        std::fs::write(&file, before).unwrap();
        std::env::set_var("USERPROFILE", &home);
        assert_eq!(installed(Agent::Claude), Some(false));
        assert_eq!(installed(Agent::Codex), None);
        assert!(set_installed(Agent::Claude, true));
        assert_eq!(installed(Agent::Claude), Some(true));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(v["hooks"]["PermissionRequest"][0]["hooks"][0]["args"], json!(["--agent", "claude"]));
        assert_eq!(v["hooks"]["PreToolUse"][0]["hooks"][0]["async"], json!(true));
        // Twice in a row: still one of ours per event.
        assert!(set_installed(Agent::Claude, true));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert!(set_installed(Agent::Claude, false));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn hub_flow() {
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let hook = |ev: &str, extra: Value| {
            let mut h = json!({"hook_event_name": ev, "session_id": "s", "cwd": "C:\\p\\proj"});
            if let (Some(o), Some(e)) = (h.as_object_mut(), extra.as_object()) {
                o.extend(e.clone());
            }
            h
        };
        let push = |hub: &mut Hub, h: Value, ts: u64| {
            hub.take(Incoming { msg: json!({"kind": "hook", "agent": "claude", "ts": ts, "hook": h}), token: 0, reply: None }, &cfg)
        };
        push(&mut hub, hook("UserPromptSubmit", json!({})), 1);
        assert_eq!(hub.view().working.len(), 1);
        let (tx, rx) = mpsc::channel();
        let h = hook("PermissionRequest", json!({"tool_name": "Bash", "tool_input": {"command": "ls"}}));
        hub.take(Incoming { msg: json!({"kind": "hook", "agent": "claude", "ts": 2, "hook": h}), token: 7, reply: Some(tx) }, &cfg);
        let v = hub.view();
        assert!(v.asking());
        hub.answer(v.items[0].id, true);
        assert_eq!(rx.recv().unwrap(), Some(true));
        push(&mut hub, hook("Stop", json!({"last_assistant_message": "Сделал."})), 3); // no-i18n
        // A late async PreToolUse doesn't bring "working" back.
        push(&mut hub, hook("PreToolUse", json!({})), 2);
        let v = hub.view();
        assert!(v.working.is_empty());
        assert_eq!(v.items[0].kind, Kind::Done { text: "Сделал.".into() }); // no-i18n
        assert_eq!(v.items[0].project, "proj");
    }

    #[test]
    fn transcript_stop_marks() {
        assert_eq!(iso_ms("1970-01-01T00:00:01.500Z"), Some(1_500));
        assert_eq!(iso_ms("2026-12-10T04:45:22.404Z"), Some(1_796_877_922_404));
        let claude = r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]},"timestamp":"1970-01-01T00:00:02.000Z","interruptedByCancel":true}"#;
        assert_eq!(stop_mark(claude), Some(2_000));
        let tool = r#"{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user for tool use]"}]}}"#;
        assert_eq!(stop_mark(tool), Some(0));
        let codex = r#"{"timestamp":"1970-01-01T00:00:03.000Z","type":"event_msg","payload":{"type":"turn_aborted","reason":"interrupted"}}"#;
        assert_eq!(stop_mark(codex), Some(3_000));
        // The words inside a tool's output are no stop.
        let quoted = r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"\"text\":\"[Request interrupted by user]\""}]}}"#;
        assert_eq!(stop_mark(quoted), None);
    }

    /// The person stops a turn (no Stop hook): "working" goes once the
    /// transcript tells; a new turn after it stays.
    #[test]
    fn stopped_turn_stops_working() {
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let tp = std::env::temp_dir().join(format!("aobs-transcript-{}.jsonl", std::process::id()));
        std::fs::write(&tp, "{\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"[Request interrupted by user]\"}]},\"interruptedByCancel\":true}\n").unwrap();
        let push = |hub: &mut Hub, ev: &str, ts: u64| {
            let h = json!({"hook_event_name": ev, "session_id": "s", "cwd": "C:\\p\\proj", "transcript_path": tp.to_string_lossy()});
            hub.take(Incoming { msg: json!({"kind": "hook", "agent": "claude", "ts": ts, "hook": h}), token: 0, reply: None }, &cfg)
        };
        let t = now_ms();
        push(&mut hub, "UserPromptSubmit", t);
        // An older stop (before this turn) doesn't count.
        assert!(!hub.look_alive(Instant::now()));
        assert_eq!(hub.view().working.len(), 1);
        let mark = format!("{{\"type\":\"user\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"[Request interrupted by user]\"}}]}},\"timestamp\":\"{}\",\"interruptedByCancel\":true}}\n", ms_iso(t + 1_000));
        let mut f = std::fs::OpenOptions::new().append(true).open(&tp).unwrap();
        f.write_all(mark.as_bytes()).unwrap();
        drop(f);
        assert!(hub.look_alive(Instant::now() + LIVE_LOOK));
        assert!(hub.view().working.is_empty());
        // Late hooks of the stopped turn don't bring it back; a new turn does.
        push(&mut hub, "PreToolUse", t + 500);
        assert!(hub.view().working.is_empty());
        push(&mut hub, "UserPromptSubmit", t + 2_000);
        assert_eq!(hub.view().working.len(), 1);
        assert!(!hub.look_alive(Instant::now() + LIVE_LOOK * 2));
        assert_eq!(hub.view().working.len(), 1);
        let _ = std::fs::remove_file(&tp);
    }

    fn ms_iso(ms: u64) -> String {
        let (secs, ms) = (ms / 1000, ms % 1000);
        let (days, rem) = (secs / 86_400, secs % 86_400);
        // Civil date from days (Howard Hinnant's algorithm).
        let z = days as i64 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + i64::from(m <= 2);
        format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{ms:03}Z", rem / 3600, rem / 60 % 60, rem % 60)
    }

    /// The agent's process ends without SessionEnd (the app closed):
    /// the session and all it shows leave.
    #[test]
    fn closed_agent_leaves() {
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let mut child = std::process::Command::new("ping.exe").args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let pid = child.id();
        let h = json!({"hook_event_name": "UserPromptSubmit", "session_id": "s", "cwd": "C:\\p\\proj"});
        hub.take(Incoming { msg: json!({"kind": "hook", "agent": "claude", "ts": now_ms(), "pid": pid, "hook": h}), token: 0, reply: None }, &cfg);
        // ping.exe isn't an agent's own exe: watched by hand here.
        let x = hub.sessions.get_mut("claude:s").unwrap();
        assert_eq!(x.born, 0);
        x.born = born_ms(pid).unwrap();
        let h = json!({"hook_event_name": "Stop", "session_id": "s", "cwd": "C:\\p\\proj"});
        hub.take(Incoming { msg: json!({"kind": "hook", "agent": "claude", "ts": now_ms(), "hook": h}), token: 0, reply: None }, &cfg);
        assert!(!hub.look_alive(Instant::now()));
        assert_eq!(hub.view().items.len(), 1);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(hub.look_alive(Instant::now() + LIVE_LOOK));
        assert!(hub.view().is_empty());
        assert!(hub.sessions.is_empty());
    }

    /// An edit that never starts is taken for a question in the agent's
    /// window; its PostToolUse takes it away.
    #[test]
    fn unstarted_call_asks() {
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let push = |hub: &mut Hub, ev: &str, ts: u64| {
            let h = json!({"hook_event_name": ev, "session_id": "s", "cwd": "C:\\p\\proj", "tool_name": "Edit", "tool_input": {"file_path": "C:\\p\\proj\\a.rs"}});
            hub.take(Incoming { msg: json!({"kind": "hook", "agent": "claude", "ts": ts, "hook": h, "host": "local_ab-1", "app": "Personal"}), token: 0, reply: None }, &cfg)
        };
        push(&mut hub, "PreToolUse", now_ms());
        assert!(hub.view().items.is_empty());
        hub.guess(Instant::now() + Duration::from_secs(10));
        let v = hub.view();
        assert_eq!(v.items[0].kind, Kind::Ask { tool: "Edit".into(), what: "a.rs".into(), live: false });
        assert_eq!(v.items[0].app, "Personal");
        push(&mut hub, "PostToolUse", now_ms());
        assert!(hub.view().items.is_empty());
        // Switched off: nothing comes in.
        let off = crate::config::AgentsCfg { claude: false, ..cfg.clone() };
        let h = json!({"hook_event_name": "Stop", "session_id": "t", "cwd": "C:\\p\\x"});
        hub.take(Incoming { msg: json!({"kind": "hook", "agent": "claude", "ts": 1, "hook": h}), token: 0, reply: None }, &off);
        assert!(hub.view().items.is_empty());
    }

    /// Codex: no guessing (its commands run outside the process we see),
    /// only its real question counts.
    #[test]
    fn codex_asks_only_for_real() {
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let pre = json!({"hook_event_name": "PreToolUse", "session_id": "s", "cwd": "C:/p/g", "tool_name": "Bash", "tool_input": {"command": "py run.py"}});
        hub.take(Incoming { msg: json!({"kind": "hook", "agent": "codex", "ts": now_ms(), "hook": pre}), token: 0, reply: None }, &cfg);
        hub.guess(Instant::now() + Duration::from_secs(60));
        assert!(hub.view().items.is_empty());
        let pre = json!({"hook_event_name": "PreToolUse", "session_id": "s", "cwd": "C:/p/g", "tool_name": "Edit", "tool_input": {"file_path": "C:/p/g/a.rs"}});
        hub.take(Incoming { msg: json!({"kind": "hook", "agent": "codex", "ts": now_ms(), "hook": pre}), token: 0, reply: None }, &cfg);
        let ask = json!({"hook_event_name": "PermissionRequest", "session_id": "s", "cwd": "C:/p/g", "tool_name": "Edit", "tool_input": {"file_path": "C:/p/g/a.rs", "description": "x"}});
        let (tx, _rx) = mpsc::channel();
        hub.take(Incoming { msg: json!({"kind": "hook", "agent": "codex", "ts": now_ms(), "hook": ask}), token: 1, reply: Some(tx) }, &cfg);
        let v = hub.view();
        assert_eq!(v.items.len(), 1);
        assert!(v.asking());
        // Its own reviewer decides: nothing in the notch, the hook lets go at once.
        AUTO_REVIEW.with(|a| a.set(true));
        let ask = json!({"hook_event_name": "PermissionRequest", "session_id": "r", "cwd": "C:/p/g", "tool_name": "Bash", "tool_input": {"command": "npm run build"}});
        let (tx, rx) = mpsc::channel();
        hub.take(Incoming { msg: json!({"kind": "hook", "agent": "codex", "ts": now_ms(), "hook": ask}), token: 2, reply: Some(tx) }, &cfg);
        AUTO_REVIEW.with(|a| a.set(false));
        assert_eq!(rx.try_recv(), Ok(None));
        assert_eq!(hub.view().items.len(), 1);
    }

    /// Codex's helper threads (no transcript) beside the user's own in the
    /// same folder: only the user's shows working, and a helper's end is
    /// no "done".
    #[test]
    fn codex_helpers_hidden() {
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let send = |hub: &mut Hub, h: Value| hub.take(Incoming { msg: json!({"kind": "hook", "agent": "codex", "ts": now_ms(), "hook": h}), token: 0, reply: None }, &cfg);
        let main = json!({"hook_event_name": "UserPromptSubmit", "session_id": "main", "cwd": "C:\\p\\t", "transcript_path": "C:\\x\\rollout-main.jsonl"});
        let help = json!({"hook_event_name": "UserPromptSubmit", "session_id": "help", "cwd": "C:\\p\\t", "transcript_path": null});
        send(&mut hub, main);
        send(&mut hub, help);
        assert_eq!(hub.view().working.len(), 1);
        send(&mut hub, json!({"hook_event_name": "Stop", "session_id": "help", "cwd": "C:\\p\\t", "last_assistant_message": "title"}));
        assert!(hub.view().items.is_empty());
        send(&mut hub, json!({"hook_event_name": "Stop", "session_id": "main", "cwd": "C:\\p\\t", "last_assistant_message": "ok"}));
        let v = hub.view();
        assert!(v.working.is_empty());
        assert_eq!(v.items.len(), 1);
    }

    #[test]
    fn session_titles() {
        let claude = "{\"type\":\"user\"}
{\"type\":\"custom-title\",\"customTitle\":\"Old\"}
{\"type\":\"custom-title\",\"customTitle\":\"New name\"}
";
        assert_eq!(title_in(claude.as_bytes(), "customTitle", ""), "New name");
        let codex = "{\"id\":\"a\",\"thread_name\":\"First\"}
{\"id\":\"b\",\"thread_name\":\"Other\"}
{\"id\":\"a\",\"thread_name\":\"Renamed\"}
";
        assert_eq!(title_in(codex.as_bytes(), "thread_name", "a"), "Renamed");
        assert_eq!(title_in(codex.as_bytes(), "thread_name", "c"), "");
    }

    #[test]
    fn app_labels_and_args() {
        assert_eq!(label_of(r"C:\Users\x\AppData\Local\Packages\Claude_p\LocalCache\Roaming\Personal\claude-code\2.1\a\claude.exe"), "Personal");
        assert_eq!(label_of(r"C:\Users\x\AppData\Local\Claude-Data\claude_pzs8\claude-code\2.1\a\claude.exe"), "");
        assert_eq!(label_of(r"C:\Users\x\AppData\Roaming\Claude\claude-code\2.1\a\claude.exe"), "");
        assert!(valid_host("local_6f325e95-72df-44c0-b551-3a4627c238e7"));
        assert!(!valid_host("local_x\" --evil"));
        assert_eq!(
            split_args(r#""C:\Program Files\A\Claude.exe" --user-data-dir="C:\U\Roaming\Personal" x"#),
            vec![r"C:\Program Files\A\Claude.exe".to_string(), r"--user-data-dir=C:\U\Roaming\Personal".into(), "x".into()]
        );
    }
}
