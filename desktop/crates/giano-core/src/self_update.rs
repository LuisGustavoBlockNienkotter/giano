//! Updating the desktop app from the Giano's own source code (GIANO-6): build the repository
//! linked to a project, then close the app and open the new executable, back in the same chat.
//!
//! The executable is the whole app (Tauri embeds the interface), so updating is swapping one
//! file. Windows refuses to overwrite or delete a running executable but lets it be RENAMED:
//! - before a build, the output `target/release/giano-desktop.exe` is renamed when it is in use
//!   (the app or its MCP servers running from it), so cargo can write the new one;
//! - to install, the running copy is renamed to `giano-desktop.old-<n>.exe` and the new build is
//!   copied in its place; the new process waits for the old one to exit, and the next start
//!   deletes the leftovers.
//!
//! An app running from a cargo `target` folder installs into `%LOCALAPPDATA%\Programs\Giano`:
//! from then on the build output is never the running executable.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};

use crate::error::{Error, Result};
use crate::process;

#[cfg(windows)]
pub const EXE_NAME: &str = "giano-desktop.exe";
#[cfg(not(windows))]
pub const EXE_NAME: &str = "giano-desktop";

/// The build that writes only the executable (no installers): `npm` in `desktop/`.
pub const BUILD_ARGS: [&str; 5] = ["run", "tauri", "build", "--", "--no-bundle"];
pub const BUILD_COMMAND: &str = "npm run tauri build -- --no-bundle";
const BUILD_TIMEOUT: Duration = Duration::from_secs(40 * 60);
/// Lines of the build output kept for the error message.
const TAIL_LINES: usize = 40;

/// Which build an executable is (`giano-desktop --versao`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildInfo {
    pub version: String,
    /// Short commit, with `+` when the tree had uncommitted changes ("" = unknown).
    pub commit: String,
    /// When it was compiled (Unix seconds).
    pub built_at: i64,
}

impl BuildInfo {
    /// "0.1.0 · abc1234+ · 09/12 14:32".
    pub fn label(&self) -> String {
        let mut parts = vec![self.version.clone()];
        if !self.commit.is_empty() {
            parts.push(self.commit.clone());
        }
        if let Some(t) = chrono::DateTime::from_timestamp(self.built_at, 0) {
            parts.push(t.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string());
        }
        parts.join(" · ")
    }

    /// JSON printed by `--versao` and read by `read_build`.
    pub fn to_json(&self) -> String {
        json!({"versao": self.version, "commit": self.commit, "compilado_em": self.built_at}).to_string()
    }

    pub fn from_json(v: &Json) -> Option<BuildInfo> {
        Some(BuildInfo {
            version: v["versao"].as_str()?.to_string(),
            commit: v["commit"].as_str().unwrap_or("").to_string(),
            built_at: v["compilado_em"].as_i64()?,
        })
    }
}

/// Claude asked (Giano tool `reiniciar_giano`) to restart into the new build when the answer ends.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RestartRequest {
    pub build: BuildInfo,
    /// Sent to the chat when the new app opens (None = nothing is sent).
    pub message: Option<String>,
}

/// Key of the tool result that carries the request (read by `claude_session`).
pub const RESTART_KEY: &str = "reinicio_giano";

impl RestartRequest {
    pub fn to_json(&self) -> Json {
        json!({
            "versao": self.build.version,
            "commit": self.build.commit,
            "compilado_em": self.build.built_at,
            "mensagem_ao_voltar": self.message,
        })
    }

    /// From a tool result (`{"reinicio_giano": {...}}`).
    pub fn from_result(result: &str) -> Option<RestartRequest> {
        let v: Json = serde_json::from_str(result.trim()).ok()?;
        let r = v.get(RESTART_KEY)?;
        Some(RestartRequest {
            build: BuildInfo::from_json(r)?,
            message: r["mensagem_ao_voltar"].as_str().map(str::trim).filter(|m| !m.is_empty()).map(String::from),
        })
    }
}

// ---------------------------------------------------------------------------
// The source code
// ---------------------------------------------------------------------------

/// The repository is the Giano itself (it has the desktop app of this identifier).
pub fn is_giano_source(repo: &Path) -> bool {
    std::fs::read_to_string(repo.join("desktop").join("src-tauri").join("tauri.conf.json"))
        .is_ok_and(|conf| conf.contains("\"app.giano.desktop\""))
}

pub fn desktop_dir(repo: &Path) -> PathBuf {
    repo.join("desktop")
}

/// Where the build writes the executable.
pub fn built_exe(repo: &Path) -> PathBuf {
    desktop_dir(repo).join("target").join("release").join(EXE_NAME)
}

/// The build of an executable, asking it (`--versao`).
pub fn read_build(exe: &Path) -> Result<BuildInfo> {
    if !exe.is_file() {
        return Err(Error::validation(format!("O executável não foi encontrado: {}", exe.display())));
    }
    let mut cmd = process::command(exe);
    cmd.arg("--versao");
    let out = process::run(cmd, None, None, Duration::from_secs(30))?;
    let line = out.stdout.lines().find(|l| l.trim_start().starts_with('{')).unwrap_or("");
    serde_json::from_str::<Json>(line)
        .ok()
        .and_then(|v| BuildInfo::from_json(&v))
        .ok_or_else(|| Error::validation(format!("{} não respondeu com a versão: é um build do Giano?", exe.display())))
}

/// The build in the repository, when it is newer than `running` (None = nothing new).
pub fn new_build(repo: &Path, running: &BuildInfo) -> Result<Option<BuildInfo>> {
    let exe = built_exe(repo);
    if !exe.is_file() {
        return Ok(None);
    }
    let built = read_build(&exe)?;
    Ok((built.built_at > running.built_at || (built.built_at == running.built_at && built != *running)).then_some(built))
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `dir/<stem>.<tag>-<n>.exe` that does not exist yet.
fn aside_name(path: &Path, tag: &str) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let dir = path.parent().unwrap_or(Path::new("."));
    let now = unix_now();
    (0..1000)
        .map(|i| dir.join(format!("{stem}.{tag}-{}{ext}", now + i)))
        .find(|p| !p.exists())
        .unwrap_or_else(|| dir.join(format!("{stem}.{tag}{ext}")))
}

/// Can the file be written (not a running executable)?
fn in_use(path: &Path) -> bool {
    path.is_file() && std::fs::OpenOptions::new().write(true).open(path).is_err()
}

/// Delete the leftovers of earlier updates next to `exe` (`<stem>.<tag>-<n>.exe`). Files still in
/// use are left for the next time.
pub fn delete_leftovers(exe: &Path, tag: &str) {
    let (Some(dir), Some(stem)) = (exe.parent(), exe.file_stem()) else { return };
    let prefix = format!("{}.{tag}", stem.to_string_lossy());
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(&prefix) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Free the build output for cargo: when the executable there is running (the app or its MCP
/// servers), rename it. Returns the new name of the renamed file.
pub fn free_build_output(repo: &Path) -> Result<Option<PathBuf>> {
    let exe = built_exe(repo);
    delete_leftovers(&exe, "em-uso");
    if !in_use(&exe) {
        return Ok(None);
    }
    let aside = aside_name(&exe, "em-uso");
    std::fs::rename(&exe, &aside).map_err(|e| {
        Error::validation(format!("Não foi possível liberar {} para o build: {e}", exe.display()))
    })?;
    Ok(Some(aside))
}

/// Run the build in `desktop/` (minutes). Each output line goes to `on_line`; on failure the
/// error has the last lines.
pub fn build(repo: &Path, cancel: Option<&AtomicBool>, on_line: &mut dyn FnMut(&str)) -> Result<BuildInfo> {
    let npm = process::find_on_path("npm")
        .ok_or_else(|| Error::validation("O npm não foi encontrado no PATH: instale o Node.js para compilar o Giano."))?;
    free_build_output(repo)?;
    let mut cmd = process::command(&npm);
    cmd.current_dir(desktop_dir(repo)).args(BUILD_ARGS).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| Error::validation(format!("Não foi possível executar o npm: {e}")))?;
    let (tx, rx) = mpsc::channel::<String>();
    let mut readers = Vec::new();
    let pipes: [Option<Box<dyn std::io::Read + Send>>; 2] = [
        child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    ];
    for pipe in pipes.into_iter().flatten() {
        let tx = tx.clone();
        readers.push(std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(std::result::Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        }));
    }
    drop(tx);
    let start = Instant::now();
    let mut tail: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let status = loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => {
                let clean = strip_ansi(&line);
                if !clean.trim().is_empty() {
                    on_line(clean.trim());
                    if tail.len() == TAIL_LINES {
                        tail.pop_front();
                    }
                    tail.push_back(clean);
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                // Both pipes closed: the process is ending.
                break child.wait()?;
            }
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        let cancelled = cancel.is_some_and(|c| c.load(Ordering::SeqCst));
        if cancelled || start.elapsed() > BUILD_TIMEOUT {
            kill_tree(&mut child);
            return Err(Error::validation(if cancelled {
                "Cancelado.".to_string()
            } else {
                format!("O build não terminou em {} min e foi interrompido.", BUILD_TIMEOUT.as_secs() / 60)
            }));
        }
    };
    for r in readers {
        let _ = r.join();
    }
    for line in rx.try_iter() {
        tail.push_back(strip_ansi(&line));
    }
    if !status.success() {
        let lines: Vec<String> = tail.into_iter().collect();
        let start = lines.len().saturating_sub(TAIL_LINES);
        return Err(Error::validation(format!("O build falhou:\n{}", lines[start..].join("\n"))));
    }
    read_build(&built_exe(repo))
}

/// npm runs the build in child processes: end them all.
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        let mut cmd = process::command("taskkill");
        cmd.args(["/F", "/T", "/PID", &child.id().to_string()]);
        let _ = process::run(cmd, None, None, Duration::from_secs(20));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn strip_ansi(line: &str) -> String {
    static ANSI: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    ANSI.get_or_init(|| regex::Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]").unwrap()).replace_all(line, "").into_owned()
}

// ---------------------------------------------------------------------------
// Installing and restarting
// ---------------------------------------------------------------------------

/// The executable is inside a cargo `target` folder (run from the build output).
pub fn in_build_dir(exe: &Path) -> bool {
    exe.ancestors().skip(1).any(|d| d.file_name().is_some_and(|n| n == "target") && d.join("CACHEDIR.TAG").is_file())
}

/// Where the new build goes: over the running executable, unless it runs from a build folder
/// (then `%LOCALAPPDATA%\Programs\Giano`).
pub fn install_path(current: &Path) -> PathBuf {
    if !in_build_dir(current) {
        return current.to_path_buf();
    }
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Programs")
        .join("Giano")
        .join(EXE_NAME)
}

/// Copy `new_exe` to `dest`, moving what is there aside first (a running executable can be
/// renamed, not overwritten). Returns where the old one went, to undo with `undo_install`.
pub fn install(new_exe: &Path, dest: &Path) -> Result<Option<PathBuf>> {
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir)?;
    }
    delete_leftovers(dest, "old");
    let old = if dest.exists() {
        let aside = aside_name(dest, "old");
        std::fs::rename(dest, &aside)
            .map_err(|e| Error::validation(format!("Não foi possível trocar {}: {e}", dest.display())))?;
        Some(aside)
    } else {
        None
    };
    if let Err(e) = std::fs::copy(new_exe, dest) {
        undo_install(dest, old.as_deref());
        return Err(Error::validation(format!("Não foi possível copiar o build novo para {}: {e}", dest.display())));
    }
    Ok(old)
}

/// Put the previous executable back.
pub fn undo_install(dest: &Path, old: Option<&Path>) {
    if let Some(old) = old {
        let _ = std::fs::remove_file(dest);
        let _ = std::fs::rename(old, dest);
    }
}

/// Start `exe` detached from this process (it must outlive it).
pub fn launch_detached(exe: &Path, args: &[String]) -> Result<()> {
    let spawn = |flags: u32| {
        let mut cmd = std::process::Command::new(exe);
        cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        if let Some(dir) = exe.parent() {
            cmd.current_dir(dir);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(flags);
        }
        #[cfg(not(windows))]
        let _ = flags;
        cmd.spawn()
    };
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let base = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    // Out of a job that would end it with this process, when the job allows it.
    spawn(base | CREATE_BREAKAWAY_FROM_JOB)
        .or_else(|_| spawn(base))
        .map(|_| ())
        .map_err(|e| Error::validation(format!("Não foi possível abrir {}: {e}", exe.display())))
}

/// Wait until the process `pid` ends (at most `timeout`).
pub fn wait_for_exit(pid: u32, timeout: Duration) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
        // SAFETY: a handle opened here, waited on and closed here.
        unsafe {
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if !handle.is_null() {
                WaitForSingleObject(handle, timeout.as_millis().min(u32::MAX as u128) as u32);
                CloseHandle(handle);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let start = Instant::now();
        while start.elapsed() < timeout && Path::new(&format!("/proc/{pid}")).exists() {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

// ---------------------------------------------------------------------------
// The `giano` CLI (GIANO-27): reinstalled from the same code when the app updates
// ---------------------------------------------------------------------------

const CLI_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// What happened to the `giano` CLI when the app updated.
#[derive(Debug, Clone, PartialEq)]
pub enum CliUpdate {
    /// Not installed with `uv tool` on this computer: nothing to do.
    NotInstalled,
    Updated,
    /// The app updated anyway; the message says why and gives the manual command.
    Failed(String),
}

/// The command that reinstalls the CLI from `repo` (shown when it fails).
pub fn cli_install_command(repo: &Path) -> String {
    format!("uv tool install \"{}\" --python 3.12 --reinstall", repo.display())
}

/// `uv tool list` has the `giano` tool (a line "giano v0.3.0").
pub fn lists_giano(uv_tool_list: &str) -> bool {
    uv_tool_list.lines().any(|l| l.split_whitespace().next() == Some("giano"))
}

/// Reinstall the `giano` CLI from `repo` with `uv tool install <repo> --python 3.12
/// --reinstall`, only when it was installed that way (`uv tool list` has it). No console
/// window, with a timeout; never an error: a failure is `CliUpdate::Failed` with the reason.
pub fn install_cli(repo: &Path) -> CliUpdate {
    let manual = || cli_install_command(repo);
    let Some(uv) = process::find_on_path("uv") else {
        // Without uv there is no `uv tool` install to update, unless a `giano` is on the PATH.
        return match process::find_on_path("giano") {
            Some(_) => CliUpdate::Failed(format!("O uv não foi encontrado no PATH. Para atualizar a CLI: {}", manual())),
            None => CliUpdate::NotInstalled,
        };
    };
    let mut list = process::command(&uv);
    list.args(["tool", "list"]);
    match process::run(list, None, None, Duration::from_secs(30)) {
        Ok(out) if out.success && lists_giano(&out.stdout) => {}
        Ok(out) if out.success => return CliUpdate::NotInstalled,
        Ok(out) => return CliUpdate::Failed(format!("uv tool list falhou: {}. Para atualizar a CLI: {}", first_line(&out.stderr), manual())),
        Err(e) => return CliUpdate::Failed(format!("{e} Para atualizar a CLI: {}", manual())),
    }
    let mut install = process::command(&uv);
    install.arg("tool").arg("install").arg(repo).args(["--python", "3.12", "--reinstall"]);
    match process::run(install, None, None, CLI_TIMEOUT) {
        Ok(out) if out.success => CliUpdate::Updated,
        Ok(out) => {
            let why = last_line(&out.stderr).or_else(|| last_line(&out.stdout)).unwrap_or_else(|| format!("código {:?}", out.code));
            CliUpdate::Failed(format!("A reinstalação da CLI falhou ({why}). Para atualizar à mão: {}", manual()))
        }
        Err(e) => CliUpdate::Failed(format!("{e} Para atualizar a CLI à mão: {}", manual())),
    }
}

fn first_line(text: &str) -> String {
    text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("sem mensagem").to_string()
}

fn last_line(text: &str) -> Option<String> {
    text.lines().map(|l| strip_ansi(l).trim().to_string()).filter(|l| !l.is_empty()).last()
}

// ---------------------------------------------------------------------------
// How the app was opened after an update
// ---------------------------------------------------------------------------

/// Arguments of the new process (`--aguardar-pid`, `--projeto`, `--chat`, `--modo`, `--mensagem`).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Startup {
    #[serde(skip)]
    pub wait_pid: Option<u32>,
    pub project_id: Option<i64>,
    pub chat_id: Option<i64>,
    pub mode: Option<String>,
    pub message: Option<String>,
    /// Opened by an update (`--atualizado`).
    pub updated: bool,
    /// The `giano` CLI was reinstalled with the update (`--cli-atualizada`, GIANO-27).
    pub cli_updated: bool,
    /// The CLI reinstall failed (`--erro-cli <mensagem>`): the warning shown on reopening.
    pub cli_error: Option<String>,
}

impl Startup {
    pub fn parse(args: &[String]) -> Startup {
        let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
        Startup {
            wait_pid: value("--aguardar-pid").and_then(|v| v.parse().ok()),
            project_id: value("--projeto").and_then(|v| v.parse().ok()),
            chat_id: value("--chat").and_then(|v| v.parse().ok()),
            mode: value("--modo").filter(|m| !m.is_empty()),
            message: value("--mensagem").filter(|m| !m.trim().is_empty()),
            updated: args.iter().any(|a| a == "--atualizado"),
            cli_updated: args.iter().any(|a| a == "--cli-atualizada"),
            cli_error: value("--erro-cli").filter(|m| !m.trim().is_empty()),
        }
    }

    pub fn to_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        let mut push = |flag: &str, v: Option<String>| {
            if let Some(v) = v {
                args.push(flag.to_string());
                args.push(v);
            }
        };
        push("--aguardar-pid", self.wait_pid.map(|p| p.to_string()));
        push("--projeto", self.project_id.map(|p| p.to_string()));
        push("--chat", self.chat_id.map(|c| c.to_string()));
        push("--modo", self.mode.clone());
        push("--mensagem", self.message.clone());
        push("--erro-cli", self.cli_error.clone());
        if self.updated {
            args.push("--atualizado".into());
        }
        if self.cli_updated {
            args.push("--cli-atualizada".into());
        }
        args
    }
}
