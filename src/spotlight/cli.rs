//! One isolated CLI invocation per submitted turn. No credential files, shell
//! quoting, or global "resume last" state. Only the chosen provider sees text.
mod models;
use super::siri::ChatMessage;
pub use models::{Catalog, FASTEST, effort_name};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::JobObjects::*,
};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    #[default]
    Codex,
    Claude,
    Antigravity,
}

impl Provider {
    pub const ALL: [Self; 3] = [Self::Codex, Self::Claude, Self::Antigravity];

    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::Antigravity => "Antigravity",
        }
    }
    fn bin(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "agy",
        }
    }

    fn program(self) -> Option<Command> {
        let home = home()?;
        let mut dirs = env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .filter(|p| p.is_absolute())
            .collect::<Vec<_>>();
        dirs.extend(
            [
                ".local/bin",
                ".bun/bin",
                ".antigravity/antigravity-cli/bin",
                ".gemini/antigravity-cli/bin",
            ]
            .map(|p| home.join(p)),
        );
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(local).join("Programs/OpenAI/Codex/bin"));
        }
        let exe = format!("{}.exe", self.bin());
        if let Some(path) = dirs.iter().map(|d| d.join(&exe)).find(|p| p.is_file()) {
            return Some(Command::new(path));
        }
        if self == Self::Antigravity {
            // T3's Windows installation keeps the active CLI outside PATH.
            let root = home.join(".t3/tools/antigravity-acp/win32-x64");
            let manifest: Value =
                serde_json::from_slice(&fs::read(root.join("active.json")).ok()?).ok()?;
            let release = manifest["releaseId"].as_str()?;
            if release.len() == 64 && release.bytes().all(|b| b.is_ascii_hexdigit()) {
                let path = root.join("versions").join(release).join(exe);
                if path.is_file() {
                    return Some(Command::new(path));
                }
            }
            return None;
        }
        // npm shims use cmd.exe. Prefer their actual JS entrypoints instead.
        let module = if self == Self::Codex {
            "@openai/codex/bin/codex.js"
        } else {
            "@anthropic-ai/claude-code/cli.js"
        };
        let script = dirs
            .iter()
            .map(|d| d.join("node_modules").join(module))
            .find(|p| p.is_file())?;
        let node = dirs
            .iter()
            .map(|d| d.join("node.exe"))
            .find(|p| p.is_file())?;
        let mut cmd = Command::new(node);
        cmd.arg(script);
        Some(cmd)
    }

    pub fn available(self) -> bool {
        self.program().is_some()
    }
}

fn home() -> Option<PathBuf> {
    env::var_os("USERPROFILE").map(PathBuf::from)
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub provider: Provider,
    pub model: String,
    pub effort: &'static str,
}

pub fn valid_model(id: &str) -> bool {
    id.len() <= 128
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/[]".contains(&b))
}

impl Choice {
    fn path() -> Option<PathBuf> {
        Some(PathBuf::from(env::var_os("LOCALAPPDATA")?).join("Glass Shell/chat.json"))
    }
    pub fn fastest(provider: Provider) -> Self {
        Self {
            provider,
            model: FASTEST.into(),
            effort: "low",
        }
    }
    fn from_json(obj: &Value) -> Option<Self> {
        let provider = Provider::ALL
            .into_iter()
            .find(|p| obj["provider"] == p.bin())?;
        let id = obj["model"]
            .as_str()
            .filter(|s| *s == FASTEST || valid_model(s))?;
        let mut choice = Self::fastest(provider);
        if !id.is_empty() || obj["effort"].is_string() {
            choice.model = id.into();
        }
        // Migrate explicit choices without changing the prior CLI effort.
        if let Some(level) = obj["effort"].as_str() {
            choice.effort = models::LEVELS
                .iter()
                .copied()
                .find(|s| *s == level)
                .unwrap_or("");
        } else if !id.is_empty() {
            choice.effort = if provider == Provider::Antigravity {
                id.rsplit_once('-')
                    .and_then(|(_, level)| models::LEVELS.iter().copied().find(|s| *s == level))
                    .unwrap_or("")
            } else {
                ""
            };
        }
        Some(choice)
    }
    pub fn load() -> Self {
        Self::path()
            .and_then(|p| fs::read(p).ok())
            .and_then(|data| serde_json::from_slice::<Value>(&data).ok())
            .and_then(|v| Self::from_json(&v))
            .unwrap_or_else(|| {
                Self::fastest(
                    Provider::ALL
                        .into_iter()
                        .find(|p| p.available())
                        .unwrap_or_default(),
                )
            })
    }
    pub fn save(&self) -> std::io::Result<()> {
        if let Some(path) = Self::path() {
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(
                path,
                json!({"provider":self.provider.bin(),"model":self.model,"effort":self.effort})
                    .to_string(),
            )?;
        }
        Ok(())
    }
    fn configure(&self, cmd: &mut Command, prompt: String) -> String {
        match self.provider {
            Provider::Codex => {
                cmd.args([
                    "exec",
                    "--ephemeral",
                    "--ignore-user-config",
                    "--sandbox",
                    "read-only",
                    "--disable",
                    "shell_tool",
                    "--disable",
                    "apps",
                    "--disable",
                    "hooks",
                    "--no-subagents",
                    "--no-read-memories",
                    "--skip-git-repo-check",
                    "--json",
                ]);
            }
            Provider::Claude => {
                cmd.args([
                    "-p",
                    "--safe-mode",
                    "--tools",
                    "",
                    "--strict-mcp-config",
                    "--no-session-persistence",
                    "--disable-slash-commands",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--include-partial-messages",
                ]);
            }
            Provider::Antigravity => {
                cmd.args([
                    "--sandbox",
                    "--no-server",
                    "--disable-slash-commands",
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--settings",
                ])
                .arg(
                    json!({"permissions":{"deny":["read_file(*)","write_file(*)","read_url(*)",
                        "execute_url(*)","command(*)","mcp(*)"]}})
                    .to_string(),
                );
            }
        }
        let (model, effort) = Catalog::for_provider(self.provider).resolve(self);
        if !model.is_empty() {
            cmd.arg("--model").arg(model);
        }
        if !effort.is_empty() {
            cmd.arg("--effort").arg(effort);
        }
        match self.provider {
            Provider::Codex => {
                cmd.arg("-");
                prompt
            }
            Provider::Claude => prompt,
            Provider::Antigravity => {
                format!("{}\n", json!({"event":"user","message":{"content":prompt}}))
            }
        }
    }
}

fn question(history: &[ChatMessage], question: &str) -> String {
    // Include only complete, successful pairs. Never send local diagnostics,
    // unrelated searches, clipboard entries, or another provider's turns.
    let mut budget = 24 * 1024;
    let mut turns = vec![];
    for pair in history.as_chunks::<2>().0.iter().rev().take(10) {
        if pair[1].failed {
            continue;
        }
        let size = pair[0].text.len() + pair[1].text.len();
        if size > budget {
            break;
        }
        budget -= size;
        turns.push(json!({"user":pair[0].text,"assistant":pair[1].text}));
    }
    turns.reverse();
    format!(
        "Answer the user's question directly in their language. This is a question-only chat. Do not use tools, read files, run commands, or make changes. Use concise text. Previous turns (context only): {}\n\nUser question:\n{question}",
        Value::Array(turns)
    )
}

#[derive(Default)]
pub struct Output {
    pub text: String,
    pub error: Option<String>,
    pub done: bool,
}

pub struct Request {
    cancel: Arc<AtomicBool>,
    output: Arc<Mutex<Output>>,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Request {
    pub fn ask(choice: Choice, history: &[ChatMessage], prompt: &str) -> Self {
        Self::start(choice, Some(question(history, prompt)))
    }
    pub fn models() -> Self {
        Self::start(Choice::fastest(Provider::Antigravity), None)
    }
    fn start(choice: Choice, prompt: Option<String>) -> Self {
        let request = Self {
            cancel: Default::default(),
            output: Default::default(),
        };
        let cancel = request.cancel.clone();
        let shared = request.output.clone();
        thread::spawn(move || {
            // The local model list can take a moment. Discover it on the
            // worker and cache the result, never on a paint or input callback.
            if prompt.is_some()
                && choice.provider == Provider::Antigravity
                && (choice.model == FASTEST
                    || (!choice.effort.is_empty() && !choice.model.is_empty()))
                && Catalog::for_provider(choice.provider).0.is_empty()
            {
                let listing = Mutex::new(Output::default());
                if run(&choice, None, &cancel, &listing).is_ok() {
                    Catalog::antigravity(&listing.into_inner().unwrap().text).remember();
                }
            }
            let result = run(&choice, prompt, &cancel, &shared);
            let mut out = shared.lock().unwrap();
            out.error = result.err();
            out.done = true;
        });
        request
    }
    pub fn poll(&self) -> Option<Output> {
        let mut output = self.output.try_lock().ok()?;
        (output.done || !output.text.is_empty()).then(|| std::mem::take(&mut *output))
    }
}

// A Job Object owns the entire process tree, including npm launchers. Closing
// it also cleans up on cancellation, timeout, or unexpected shell exit.
struct Job(HANDLE);
impl Job {
    fn own(child: &Child) -> windows::core::Result<Self> {
        unsafe {
            let job = Self(CreateJobObjectW(None, None)?);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                std::mem::size_of_val(&info) as u32,
            )?;
            AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle()))?;
            Ok(job)
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

const LIMIT: usize = 96 * 1024;

#[derive(Default)]
struct Stream {
    emitted: usize,
    error: String,
    complete: bool,
    fallback: String,
}

impl Stream {
    // Whitelist only assistant text. In particular never surface reasoning,
    // command output, the input transcript, or initialization metadata.
    fn event(&mut self, provider: Provider, v: &Value) -> String {
        let mut full = false;
        let text = match provider {
            Provider::Codex => match v["type"].as_str() {
                Some("item.completed")
                    if v["item"]["type"] == "agent_message"
                        && v["item"]["phase"] != "commentary" =>
                {
                    self.fallback = v["item"]["text"].as_str().unwrap_or("").into();
                    ""
                }
                Some("turn.completed") => {
                    self.complete = true;
                    return std::mem::take(&mut self.fallback);
                }
                Some("turn.failed" | "error") => {
                    self.error = v["error"]["message"]
                        .as_str()
                        .or(v["message"].as_str())
                        .unwrap_or("Failed")
                        .into();
                    ""
                }
                _ => "",
            },
            Provider::Claude => match v["type"].as_str() {
                Some("stream_event") if v["event"]["delta"]["type"] == "text_delta" => {
                    v["event"]["delta"]["text"].as_str().unwrap_or("")
                }
                Some("result") if v["is_error"] == true => {
                    self.error = v["result"].as_str().unwrap_or("Failed").into();
                    ""
                }
                Some("result") => {
                    self.complete = true;
                    full = true;
                    v["result"].as_str().unwrap_or("")
                }
                _ => "",
            },
            Provider::Antigravity => match v["event"].as_str() {
                Some("step_update") if v["step_update"]["step_type"] == "agent_response" => {
                    v["step_update"]["text_delta"].as_str().unwrap_or("")
                }
                Some("result") if v["result"]["status"] == "ERROR" => {
                    self.error = v["result"]["error"].as_str().unwrap_or("Failed").into();
                    ""
                }
                Some("result") => {
                    self.complete = true;
                    full = true;
                    v["result"]["response"].as_str().unwrap_or("")
                }
                _ => "",
            },
        };
        if full && self.emitted > 0 {
            return String::new();
        }
        self.emitted += text.len();
        text.into()
    }
}

fn diagnostic(provider: Provider, message: &str) -> String {
    let s = message.to_lowercase();
    let name = provider.name();
    let reason = if [
        "login",
        "sign in",
        "not logged",
        "unauth",
        "authentication",
        "401",
        "credential",
    ]
    .iter()
    .any(|t| s.contains(t))
    {
        "Sign in to the CLI in a terminal, then try again."
    } else if [
        "quota",
        "rate limit",
        "usage limit",
        "429",
        "credit",
        "overloaded",
    ]
    .iter()
    .any(|t| s.contains(t))
    {
        "Usage limit reached. Try later or select a different model."
    } else if s.contains("model") {
        "That model may be unavailable. Try CLI default or another model."
    } else if s.contains("flag")
        || s.contains("unknown option")
        || s.contains("unexpected argument")
    {
        "Update the CLI to use its non-interactive chat mode."
    } else {
        "No complete answer received. Check the CLI login and connection, then try again."
    };
    format!("{name} · {reason}")
}

fn run(
    choice: &Choice,
    prompt: Option<String>,
    cancel: &AtomicBool,
    output: &Mutex<Output>,
) -> Result<(), String> {
    let provider = choice.provider;
    let listing = prompt.is_none();
    let mut cmd = provider.program().ok_or_else(|| {
        format!(
            "{} is unavailable. Install {} and sign in, or choose another provider.",
            provider.name(),
            provider.bin()
        )
    })?;
    let input = if let Some(prompt) = prompt {
        choice.configure(&mut cmd, prompt)
    } else {
        cmd.arg("models");
        String::new()
    };
    let dir = tempfile::Builder::new()
        .prefix("glass-chat-")
        .tempdir()
        .map_err(|_| "Could not create a temporary chat folder.")?;
    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut child = cmd
        .current_dir(dir.path())
        .creation_flags(0x08000000)
        .env_remove("CLAUDECODE")
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CODEX_SESSION_ID")
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start {} ({e}).", provider.name()))?;
    let job = Job::own(&child).map_err(|_| {
        let _ = child.kill();
        let _ = child.wait();
        "Could not start an isolated CLI session."
    })?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let start = Instant::now();
    let deadline = Duration::from_secs(if listing { 15 } else { 180 });
    thread::scope(|scope| {
        scope.spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
            drop(stdin);
        });
        let errors = scope.spawn(move || {
            let mut err = vec![];
            let mut reader = BufReader::new(stderr);
            let _ = reader.by_ref().take(16384).read_to_end(&mut err);
            let _ = std::io::copy(&mut reader, &mut std::io::sink());
            String::from_utf8_lossy(&err).into_owned()
        });
        let reader = scope.spawn(move || {
            let mut stream = Stream::default();
            let mut bytes = 0;
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                if reader
                    .by_ref()
                    .take(1024 * 1024)
                    .read_line(&mut line)
                    .unwrap_or_default()
                    == 0
                {
                    break;
                }
                let piece = if listing {
                    line.clone()
                } else if let Ok(v) = serde_json::from_str(&line) {
                    stream.event(provider, &v)
                } else {
                    continue;
                };
                if piece.is_empty() {
                    continue;
                }
                bytes += piece.len();
                if bytes > LIMIT {
                    break;
                }
                output.lock().unwrap().text.push_str(&piece);
            }
            (stream, bytes)
        });
        let status = loop {
            if cancel.load(Ordering::Acquire) || start.elapsed() > deadline {
                break None;
            }
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Err(_) => break None,
                Ok(None) => thread::sleep(Duration::from_millis(25)),
            }
        };
        drop(job);
        let _ = child.wait();
        let (stream, bytes) = reader.join().unwrap();
        let stderr = errors.join().unwrap();
        let Some(status) = status else {
            return Err(format!(
                "{} took too long to respond. Try again.",
                provider.name()
            ));
        };
        if bytes > LIMIT {
            return Err("Answer too long. Ask for a shorter version.".into());
        }
        if !status.success() || (!listing && !stream.complete) || bytes == 0 {
            return Err(diagnostic(provider, &format!("{} {stderr}", stream.error)));
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_and_explicit_selections_survive_migration() {
        let old = |id| Choice::from_json(&json!({"provider":"codex","model":id})).unwrap();
        assert_eq!(old(""), Choice::fastest(Provider::Codex));
        assert_eq!(old("my-choice").model, "my-choice");
        let v = json!({"provider":"codex","model":"","effort":""});
        assert_eq!(Choice::from_json(&v).unwrap().model, "");
        let v = json!({"provider":"claude","model":FASTEST,"effort":"high"});
        let c = Choice::from_json(&v).unwrap();
        assert_eq!(
            Catalog::for_provider(c.provider).resolve(&c),
            ("haiku".into(), "high")
        );
    }

    #[test]
    fn prompts_stay_on_stdin_and_models_are_one_argument() {
        for provider in Provider::ALL {
            let choice = Choice {
                provider,
                model: "some-model:1.0".into(),
                effort: "medium",
            };
            let mut cmd = Command::new("unused");
            let input = choice.configure(&mut cmd, "hello \n\"世界\" & %PATH%".into());
            let args = cmd
                .get_args()
                .map(|a| a.to_str().unwrap())
                .collect::<Vec<_>>();
            assert!(args.windows(2).any(|p| p == ["--model", "some-model:1.0"]));
            assert!(args.windows(2).any(|p| p == ["--effort", "medium"]));
            assert!(!args.iter().any(|a| a.contains("hello")));
            assert!(input.contains("世界"));
            if provider == Provider::Antigravity {
                assert_eq!(input.lines().count(), 1);
                let v: Value = serde_json::from_str(&input).unwrap();
                assert_eq!(v["message"]["content"], "hello \n\"世界\" & %PATH%");
            }
        }
        assert!(!valid_model("--flag"));
        assert!(!valid_model("two words"));
        assert!(!valid_model("x&exit"));
        assert!(valid_model("sonnet[1m]"));
    }

    #[test]
    fn codex_ignores_everything_but_the_last_answer() {
        let mut s = Stream::default();
        for (kind, phase, text) in [
            ("reasoning", "analysis", "hidden"),
            ("agent_message", "commentary", "status"),
            ("agent_message", "final_answer", "Answer"),
            ("command_execution", "final_answer", "output"),
        ] {
            assert_eq!(
                s.event(
                    Provider::Codex,
                    &json!({"type":"item.completed","item":{"type":kind,"phase":phase,"text":text}})
                ),
                ""
            );
        }
        assert_eq!(
            s.event(Provider::Codex, &json!({"type":"turn.completed"})),
            "Answer"
        );
        assert!(s.complete);
    }

    #[test]
    fn streaming_text_is_not_duplicated_or_mixed_with_thinking() {
        let mut s = Stream::default();
        for (kind, text) in [("thinking_delta", "secret"), ("text_delta", "Hello")] {
            let v = json!({"type":"stream_event","event":{"delta":{"type":kind,"text":text}}});
            assert_eq!(
                s.event(Provider::Claude, &v),
                if kind == "text_delta" { "Hello" } else { "" }
            );
        }
        assert_eq!(
            s.event(Provider::Claude, &json!({"type":"result","result":"Hello"})),
            ""
        );
        assert!(s.complete);
        let mut s = Stream::default();
        for kind in ["user_input", "thinking", "agent_response"] {
            let v = json!({"event":"step_update","step_update":{"step_type":kind,"text_delta":"Hello"}});
            assert_eq!(
                s.event(Provider::Antigravity, &v),
                if kind == "agent_response" {
                    "Hello"
                } else {
                    ""
                }
            );
        }
        assert_eq!(
            s.event(
                Provider::Antigravity,
                &json!({"event":"result","result":{"response":"Hello"}})
            ),
            ""
        );
        assert!(s.complete);
        let mut s = Stream::default();
        assert_eq!(
            s.event(
                Provider::Antigravity,
                &json!({"event":"result","result":{"response":"No deltas"}})
            ),
            "No deltas"
        );
    }

    #[test]
    fn only_successful_turns_in_current_chat_are_forwarded() {
        let msg = |text: &str, is_user, failed| ChatMessage {
            is_user,
            text: text.to_owned(),
            failed,
            sent_at: Instant::now(),
        };
        let prompt = question(
            &[
                msg("one", true, false),
                msg("two", false, false),
                msg("three", true, false),
                msg("error", false, true),
            ],
            "four?",
        );
        assert!(prompt.contains("one") && prompt.contains("two") && prompt.ends_with("four?"));
        assert!(!prompt.contains("three") && !prompt.contains("error"));
    }

    #[test]
    fn provider_errors_are_actionable_and_redacted() {
        let mut stream = Stream::default();
        let err = json!({"event":"result","result":{"status":"ERROR","error":"401 invalid credential: example-token"}});
        assert!(stream.event(Provider::Antigravity, &err).is_empty());
        assert!(!stream.complete);
        let message = diagnostic(Provider::Antigravity, &stream.error);
        assert!(message.contains("Sign in") && !message.contains("example-token"));
    }
}
