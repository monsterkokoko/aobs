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

use std::collections::HashMap;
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
    pub cfg: crate::config::AgentsCfg,
    pub view: View,
}

impl State {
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
    let name = HSTRING::from(pipe_name());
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
                None,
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
    let exe = std::env::var("CLAUDE_CODE_EXECPATH").unwrap_or_default();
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
    let hwnd = if matches!(event.as_str(), "PreToolUse" | "PostToolUse" | "PostToolUseFailure") { 0 } else { agent_window() };    // Only what the notch uses travels (tool output can be huge).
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
    ] {
        if let Some(v) = hook.get(k) {
            slim.insert(k.into(), v.clone());
        }
    }
    // The agent's process (to see whether a tool call has started): told
    // once a turn is enough.
    let tool_event = matches!(event.as_str(), "PreToolUse" | "PostToolUse" | "PostToolUseFailure");
    let pid = if tool_event { 0 } else { agent_pid() };
    let msg = json!({
        "kind": "hook", "agent": agent.id(), "ts": now_ms(), "hwnd": hwnd, "hook": Value::Object(slim),
        "host": host_session(), "app": app_label(), "pid": pid,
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
        eprintln!("aobs --say \"текст\" [--title \"заголовок\"]");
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
            eprintln!("aobs не запущен");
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
    due: Instant,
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

fn key_hash(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// `pid` has a child (other than our own hooks) started after `ts` (ms).
fn started_child(pid: u32, ts: u64) -> bool {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    processes().iter().filter(|p| p.1 == pid && !p.2.eq_ignore_ascii_case("aobs.exe") && !p.2.eq_ignore_ascii_case("conhost.exe")).any(|p| unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, p.0) else { return false };
        let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let ok = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok();
        let _ = CloseHandle(h);
        let t = ((c.dwHighDateTime as u64) << 32 | c.dwLowDateTime as u64).saturating_sub(116_444_736_000_000_000) / 10_000;
        ok && t + 500 >= ts
    })
}

#[derive(Default)]
pub struct Hub {
    items: Vec<Item>,
    sessions: HashMap<String, Session>,
    next_id: u64,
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
        // Its first question.
        "AskUserQuestion" => input
            .get("questions")
            .and_then(|q| q.get(0))
            .and_then(|q| q.get("question"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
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

/// A tool's name for people.
pub fn tool_word(tool: &str) -> String {
    match tool {
        t if is_question(t) => "Вопрос".into(),
        "Bash" | "PowerShell" | "shell" | "exec_command" | "local_shell" => "Команда".into(),
        "Edit" | "MultiEdit" | "apply_patch" | "NotebookEdit" => "Правка".into(),
        "Write" => "Новый файл".into(),
        "Read" => "Чтение".into(),
        "WebFetch" | "WebSearch" => "Интернет".into(),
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
                if now < p.due {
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
                    if let Some(r) = inc.reply {
                        let _ = r.send(None);
                    }
                    return;
                }
                let h = m.get("hook").cloned().unwrap_or(Value::Null);
                let ev = s(&h, "hook_event_name");
                let sid = format!("{}:{}", agent.id(), s(&h, "session_id"));
                let project = project_of(&s(&h, "cwd"));
                let pid = m.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32;
                let now = Instant::now();
                let sess = self.sessions.entry(sid.clone()).or_insert(Session {
                    agent,
                    app: app.clone(),
                    project: project.clone(),
                    host: host.clone(),
                    hwnd: 0,
                    pid: 0,
                    working: None,
                    last_seen: now,
                    stopped_ts: 0,
                    pending: Vec::new(),
                });
                sess.last_seen = now;
                if !project.is_empty() {
                    sess.project = project.clone();
                }
                if hwnd != 0 {
                    sess.hwnd = hwnd;
                }
                if pid != 0 {
                    sess.pid = pid;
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
                            if let (Some((after, shell)), Some(x)) = (guess_after(&tool), self.sessions.get_mut(&sid)) {
                                if !x.pending.iter().any(|p| p.key == key) {
                                    let what = tool_what(&tool, h.get("tool_input").unwrap_or(&Value::Null));
                                    // The hook came a moment after the call: count from its time.
                                    let late = Duration::from_millis(now_ms().saturating_sub(ts).min(5_000));
                                    let due = (now + Duration::from_secs_f32(after)).checked_sub(late).unwrap_or(now);
                                    x.pending.push(Pending { key: key.clone(), tool, what, ts, due, shell });
                                }
                            }
                        }
                    }
                    "PostToolUse" | "PostToolUseFailure" | "PermissionDenied" => {
                        self.settle(&sid, Some(&key));
                        self.unpend(&sid, Some(&key));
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
                        // A question with choices isn't a yes/no: it's answered
                        // in the agent's window (the notch only calls).
                        let live = cfg.answer && inc.reply.is_some() && !is_question(&tool);
                        let wait = Duration::from_secs_f32(cfg.wait.clamp(10.0, 590.0));
                        let reply = inc.reply;
                        let it = self.add(agent, project, sid.clone(), Kind::Ask { tool, what, live }, hwnd);
                        it.tool_key = key;
                        it.token = inc.token;
                        if live {
                            it.reply = reply;
                            it.deadline = Some(now + wait);
                        } else if let Some(r) = reply {
                            let _ = r.send(None);
                        }
                        work(true, &mut self.sessions);
                    }
                    "Notification" => {
                        let t = s(&h, "notification_type");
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

    /// When the hub next needs a look (a question's time running out).
    pub fn wake_at(&self) -> Option<Instant> {
        let pend = self.sessions.values().flat_map(|x| x.pending.iter().map(|p| p.due));
        self.items.iter().filter_map(|i| i.deadline).chain(pend).min()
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
            .filter_map(|(sid, x)| {
                x.working.map(|t| Working { key: key_hash(sid), agent: x.agent, app: x.app.clone(), project: x.project.clone(), secs: (now - t).as_secs_f32() })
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
        self.add(Agent::Codex, "site".into(), "x:2".into(), Kind::Done { text: "Сделал форму входа, тесты проходят".into() }, 0);
        self.add(Agent::Claude, "notes".into(), "say:claude".into(), Kind::Say { title: String::new(), text: "Глянь на экран: открыл окно настроек".into() }, 0).app = "Personal".into();
        let now = Instant::now();
        self.sessions.insert(
            "c:1".into(),
            Session {
                agent: Agent::Claude,
                app: String::new(),
                project: "aobs".into(),
                host: String::new(),
                hwnd: 0,
                pid: 0,
                working: Some(now - Duration::from_secs(95)),
                last_seen: now,
                stopped_ts: 0,
                pending: Vec::new(),
            },
        );
        self.sessions.insert(
            "c:3".into(),
            Session {
                agent: Agent::Claude,
                app: "Personal".into(),
                project: "notes".into(),
                host: String::new(),
                hwnd: 0,
                pid: 0,
                working: Some(now - Duration::from_secs(12)),
                last_seen: now,
                stopped_ts: 0,
                pending: Vec::new(),
            },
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
    let mut cmd = std::process::Command::new(exe);
    if let Some(d) = args.iter().find(|a| a.starts_with("--user-data-dir=")) {
        cmd.arg(d);
    }
    cmd.arg(format!("claude://claude.ai/epitaxy/{host}"));
    match cmd.spawn() {
        Ok(_) => {}
        Err(e) => crate::applog::line(&format!("agents: session link not opened ({e})")),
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
        // (event, matcher, waits for the answer, timeout s)
        let events: &[(&str, bool, bool, u32)] = &[
            ("SessionStart", false, true, 10),
            ("UserPromptSubmit", false, false, 10),
            ("PreToolUse", true, false, 10),
            ("PostToolUse", true, false, 10),
            ("PermissionRequest", true, true, 600),
            ("Notification", false, false, 10),
            ("Stop", false, false, 10),
            ("SessionEnd", false, false, 5),
        ];
        for &(ev, matcher, sync, timeout) in events {
            if agent == Agent::Codex && ev == "Notification" {
                continue;
            }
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
        if cmd != want {
            set_installed(agent, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(one_line("\n## Готово\n\nвсё", 50), "Готово");
        assert_eq!(one_line("```rust\nfn x\n```", 50), "fn x");
        assert_eq!(one_line("abcdef", 4), "abc…");
    }

    /// A question with choices only calls: the hook gets no decision.
    #[test]
    fn choice_question_is_not_a_permission() {
        let cfg = crate::config::AgentsCfg::default();
        let mut hub = Hub::default();
        let (tx, rx) = mpsc::channel();
        let h = json!({"hook_event_name": "PermissionRequest", "session_id": "q", "cwd": "C:/p/proj",
            "tool_name": "AskUserQuestion", "tool_input": {"questions": [{"question": "Кто нажал?"}]}});
        hub.take(Incoming { msg: json!({"kind": "hook", "agent": "claude", "ts": 1, "hook": h}), token: 3, reply: Some(tx) }, &cfg);
        assert_eq!(rx.recv().unwrap(), None);
        let v = hub.view();
        assert!(!v.asking());
        assert!(matches!(&v.items[0].kind, Kind::Ask { what, live: false, .. } if what == "Кто нажал?"));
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
        assert_eq!(exchange(&json!({"kind": "say", "agent": "claude", "text": "привет", "cwd": r"C:\p\x"}), false), None);
        let t0 = Instant::now();
        while hub.view().items.is_empty() {
            assert!(t0.elapsed() < Duration::from_secs(5), "message never came");
            hub.poll(&cfg);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(hub.view().items[0].kind, Kind::Say { title: String::new(), text: "привет".into() });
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
        push(&mut hub, hook("Stop", json!({"last_assistant_message": "Сделал."})), 3);
        // A late async PreToolUse doesn't bring "working" back.
        push(&mut hub, hook("PreToolUse", json!({})), 2);
        let v = hub.view();
        assert!(v.working.is_empty());
        assert_eq!(v.items[0].kind, Kind::Done { text: "Сделал.".into() });
        assert_eq!(v.items[0].project, "proj");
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
