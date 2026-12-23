//! The daily update offer, for a person at their own terminal. At most once a day a
//! background lookup asks GitHub for a newer build of this program's channel and caches
//! the answer; the command that started it never waits. When a newer build is cached, the
//! next command a person types asks whether to update first. Hooks, agents, CI, pipes and
//! anything this can't place stay silent: they never start a lookup, see a question or
//! have the program replaced under them.
use super::{COMMIT, Channel, REPO, VERSION, built_nightly, download_within, read_json, short};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

/// How often a lookup may start, in seconds.
const DAY: u64 = 24 * 60 * 60;
/// How long the background lookup gives each request, in seconds. Nothing waits on it.
const LOOKUP_SECONDS: u64 = 5;
/// The cache and its lock, in the machine's state folder.
const CACHE: &str = "updates.json";
const LOCK: &str = "updates.lock";
/// What the background lookup writes when it fails, so a broken lookup can be read later.
const LOG: &str = "update-check.log";
/// The hidden `astrolabe update` flag that runs one lookup and writes the cache.
pub const LOOKUP_FLAG: &str = "--lookup";

/// Set by agent apps and CI in the commands they run, or by a person who wants no offers.
/// Any of these, set to anything, means nobody is there to answer.
const UNATTENDED_VARS: [&str; 9] = [
    "ASTROLABE_NO_UPDATE_CHECK",
    "CI",
    "GITHUB_ACTIONS",
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CODEX_THREAD_ID",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
    "CODEX_MANAGED_BY_NPM",
];

/// Shells a person types into. The program's parent has to be one of these.
const SHELLS: [&str; 10] = [
    "sh",
    "bash",
    "zsh",
    "fish",
    "dash",
    "ksh",
    "nu",
    "pwsh",
    "powershell",
    "cmd",
];

/// Ancestors that mean an agent or a script runtime started the shell, even one with a
/// terminal: agents can allocate one. Matched against the start of a process's name.
const UNATTENDED_ANCESTORS: [&str; 5] = ["claude", "codex", "node", "cursor", "windsurf"];
/// Git runs hooks through a shell. Matched whole, since Git Bash's own launcher
/// (`git-bash`) starts a person's terminal.
const GIT: &str = "git";

#[derive(Serialize, Deserialize, Default, Debug, PartialEq, Eq, Clone)]
struct Cache {
    /// The build this was written for. A cache from another build says nothing about this
    /// one, so it reads as empty.
    build: String,
    /// When a lookup last started, in seconds since 1970, whether or not it succeeded, so
    /// concurrent commands and an offline machine stay quiet until the next day.
    attempted: u64,
    /// A newer build the last successful lookup found.
    offer: Option<Offer>,
    /// The offer a person last turned down, by its label: asked again only for a newer one.
    declined: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
struct Offer {
    /// How it reads: `0.8.0`, or `0.8.0 nightly 1a2b3c4`.
    label: String,
}

/// This build's identity, when it has one: builds from source carry no commit, so nothing
/// can say whether a published build is newer, and they are never offered one.
fn build() -> Option<&'static str> {
    COMMIT
}

fn channel() -> Channel {
    if built_nightly() {
        Channel::Nightly
    } else {
        Channel::Release
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Whether a lookup may start: none has in the last day. A clock set back counts as due,
/// or a cache from the future would silence the check for good.
fn due(attempted: u64, now: u64) -> bool {
    now < attempted || now - attempted >= DAY
}

/// The commands a person types. Everything else (hooks, the board server, agent commands
/// such as effort saves, update and install themselves, `--version`) never checks.
fn person_command(args: &[&str]) -> bool {
    match args {
        [
            "on" | "off" | "status" | "efforts" | "repo" | "setup" | "notes",
            ..,
        ] => true,
        ["home", rest @ ..] => !rest.iter().any(|w| {
            w.starts_with("--serve") || *w == "--preview" || *w == crate::home::HANDOVER_FLAG
        }),
        _ => false,
    }
}

/// Whether an environment, read through `var`, says an agent or CI runs this.
fn marked_unattended(var: &dyn Fn(&str) -> bool) -> bool {
    UNATTENDED_VARS.iter().any(|name| var(name))
}

/// A process name as the lists above have it: its file name, lowercase, without `.exe`
/// and without the `-` a login shell's name starts with.
fn plain(name: &str) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let name = name.trim_start_matches('-').to_ascii_lowercase();
    name.strip_suffix(".exe")
        .map_or(name.clone(), str::to_owned)
}

/// Whether the parent chain, nearest first, is a person's: a shell started this program,
/// and nothing above it is an agent, script runtime or Git. An empty chain is unknown and
/// so isn't a person's.
fn person_chain(chain: &[String]) -> bool {
    let Some(parent) = chain.first() else {
        return false;
    };
    let parent = plain(parent);
    SHELLS.contains(&parent.as_str())
        && !chain.iter().any(|name| {
            let name = plain(name);
            name == GIT || UNATTENDED_ANCESTORS.iter().any(|a| name.starts_with(a))
        })
}

/// This program's ancestors' names, nearest first, at most 16 of them.
#[cfg(windows)]
fn ancestors() -> Vec<String> {
    use std::collections::HashMap;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    let mut parents: HashMap<u32, (u32, String)> = HashMap::new();
    // Safety: the snapshot handle is checked and closed; the entry is a plain struct whose
    // size field is set before the first call, as the API requires.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            parents.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    let mut chain = Vec::new();
    let mut pid = std::process::id();
    while chain.len() < 16 {
        let Some((parent, _)) = parents.get(&pid) else {
            break;
        };
        let Some((_, name)) = parents.get(parent) else {
            break;
        };
        if *parent == pid || *parent == 0 {
            break;
        }
        chain.push(name.clone());
        pid = *parent;
    }
    chain
}

#[cfg(not(windows))]
fn ancestors() -> Vec<String> {
    let mut chain = Vec::new();
    let mut pid = std::process::id().to_string();
    while chain.len() < 16 {
        let Ok(out) = Command::new("ps")
            .args(["-o", "ppid=", "-p", &pid])
            .output()
        else {
            break;
        };
        let parent = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if parent.is_empty() || parent == "0" || parent == pid {
            break;
        }
        let Ok(out) = Command::new("ps")
            .args(["-o", "comm=", "-p", &parent])
            .output()
        else {
            break;
        };
        let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if name.is_empty() {
            break;
        }
        chain.push(name);
        if parent == "1" {
            break;
        }
        pid = parent;
    }
    chain
}

/// Whether a person is at this terminal, from what's cheap to ask first: every standard
/// stream is a terminal and nothing in the environment says an agent or CI. The parent
/// chain is asked separately, only when there's something to do.
fn at_terminal() -> bool {
    std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::io::stderr().is_terminal()
        && !marked_unattended(&|name| std::env::var_os(name).is_some())
}

fn state() -> Option<PathBuf> {
    crate::activate::state_dir()
}

fn read(dir: &Path, build: &str) -> Cache {
    let cache = read_json(&dir.join(CACHE))
        .ok()
        .and_then(|v| serde_json::from_value::<Cache>(v).ok())
        .filter(|c| c.build == build);
    cache.unwrap_or_else(|| Cache {
        build: build.to_owned(),
        ..Cache::default()
    })
}

fn write(dir: &Path, cache: &Cache) {
    let Ok(text) = serde_json::to_string_pretty(cache) else {
        return;
    };
    let path = dir.join(CACHE);
    let temporary = dir.join(format!("{CACHE}.{}", std::process::id()));
    if std::fs::write(&temporary, text).is_ok() && std::fs::rename(&temporary, &path).is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

/// Run `change` on the cache under the machine's update lock, writing back what it
/// returns. Busy or broken means no news: the caller goes on without it.
fn locked<T>(
    dir: &Path,
    build: &str,
    change: impl FnOnce(Cache) -> (Option<Cache>, T),
) -> Option<T> {
    use fs4::fs_std::FileExt;
    std::fs::create_dir_all(dir).ok()?;
    let file = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK))
        .ok()?;
    if !FileExt::try_lock_exclusive(&file).ok()? {
        return None;
    }
    let (next, result) = change(read(dir, build));
    if let Some(next) = next {
        write(dir, &next);
    }
    let _ = FileExt::unlock(&file);
    Some(result)
}

/// What a person's command should do before it runs.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Nothing,
    Ask(Offer),
    Look,
}

/// From the cache: ask about a cached offer not yet declined, else start a lookup when one
/// is due. Starting one records the attempt in the same write.
fn decide(cache: &Cache, now: u64) -> (Option<Cache>, Step) {
    if let Some(offer) = &cache.offer
        && cache.declined.as_deref() != Some(offer.label.as_str())
    {
        return (None, Step::Ask(offer.clone()));
    }
    if due(cache.attempted, now) {
        let next = Cache {
            attempted: now,
            ..cache.clone()
        };
        return (Some(next), Step::Look);
    }
    (None, Step::Nothing)
}

/// Before a command runs: start the day's lookup or ask about a newer build. Returns the
/// exit code to leave with when the command was run again by the updated program;
/// otherwise the command runs here as usual.
pub fn before(args: &[&str]) -> Option<i32> {
    let build = build()?;
    if !person_command(args) || !at_terminal() {
        return None;
    }
    let dir = state()?;
    // The parent chain costs a few process reads, so it's asked only when there's
    // something to do, and before anything is written.
    let step = locked(&dir, build, |cache| match decide(&cache, now()) {
        (_, Step::Nothing) => (None, Step::Nothing),
        (next, step) if person_chain(&ancestors()) => (next, step),
        _ => (None, Step::Nothing),
    })?;
    match step {
        Step::Nothing => None,
        Step::Look => {
            spawn_lookup(&dir);
            None
        }
        Step::Ask(offer) => ask(&dir, build, &offer, args),
    }
}

fn ask(dir: &Path, build: &str, offer: &Offer, args: &[&str]) -> Option<i32> {
    let mut err = std::io::stderr();
    let _ = write!(
        err,
        "Astrolabe {} is available (this is {}). Updating reinstalls the plugin, so close your agent sessions first.\nUpdate before continuing? [y/N] ",
        offer.label,
        super::version_line().trim_start_matches("astrolabe ")
    );
    let _ = err.flush();
    let mut answer = String::new();
    let yes = std::io::stdin().lock().read_line(&mut answer).is_ok()
        && matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes");
    if !yes {
        locked(dir, build, |cache| {
            let next = Cache {
                declined: Some(offer.label.clone()),
                ..cache
            };
            (Some(next), ())
        });
        return None;
    }
    let channel = match channel() {
        Channel::Nightly => "nightly",
        Channel::Release => "release",
    };
    let updated = super::command(&["--channel", channel]);
    match &updated {
        Ok(text) if !text.is_empty() => eprintln!("{text}"),
        Err(why) => eprintln!("{why}"),
        _ => {}
    }
    // Run the command once more with the program now installed, same words and folder.
    // When the update failed and this copy is still the installed one, carry on with it.
    let installed = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .and_then(|folder| crate::install::installed_program(&folder).ok().flatten());
    match (updated, installed) {
        (Ok(_), Some(program)) => {
            let status = Command::new(&program).args(args).status();
            Some(status.ok().and_then(|s| s.code()).unwrap_or(1))
        }
        (Ok(_), None) => {
            eprintln!(
                "The update finished, but the installed program couldn't be found to run your command again. Run it again yourself."
            );
            Some(1)
        }
        (Err(_), Some(_)) => {
            eprintln!("Carrying on with the installed copy, which is unchanged.");
            None
        }
        (Err(_), None) => {
            eprintln!(
                "The installed program couldn't be confirmed after the failed update, so your command didn't run. The message above says what to do."
            );
            Some(1)
        }
    }
}

/// Start the day's lookup as its own process, which outlives this command.
fn spawn_lookup(dir: &Path) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let log = std::fs::File::options()
        .create(true)
        .append(true)
        .open(dir.join(LOG))
        .ok();
    let mut cmd = Command::new(exe);
    cmd.args(["update", LOOKUP_FLAG])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log.map_or(Stdio::null(), Stdio::from));
    crate::notes::detach(&mut cmd);
    let _ = cmd.spawn();
}

/// `0.8.0` from `v0.8.0`, as three numbers, for comparing releases.
fn release_version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text
        .trim_start_matches('v')
        .split('.')
        .map(|p| p.parse::<u64>().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

/// Whether release `tag` is newer than this program's version.
fn newer_release(tag: &str, version: &str) -> bool {
    matches!((release_version(tag), release_version(version)), (Some(t), Some(v)) if t > v)
}

/// The background lookup: one request (two for a nightly, whose ancestry is checked),
/// written to the cache. A failure leaves the cache as it was, which says no news.
pub fn lookup() -> Result<String, String> {
    let build = build().ok_or("this build names no commit, so it has nothing to compare")?;
    let dir = state().ok_or("no state folder")?;
    let found = newer(&dir.join(format!("lookup-{}", std::process::id())), build);
    let offer = found?;
    locked(&dir, build, |cache| {
        let next = Cache {
            offer: offer.clone(),
            ..cache
        };
        (Some(next), ())
    })
    .ok_or("the update cache was busy")?;
    Ok(String::new())
}

fn newer(scratch: &Path, build: &str) -> Result<Option<Offer>, String> {
    std::fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    let result = newer_in(scratch, build);
    let _ = std::fs::remove_dir_all(scratch);
    result
}

fn newer_in(scratch: &Path, build: &str) -> Result<Option<Offer>, String> {
    let api = "https://api.github.com/repos/NateChristiansen/Astrolabe";
    match channel() {
        Channel::Release => {
            let path = scratch.join("latest.json");
            download_within(
                &format!("{api}/releases/latest"),
                &path,
                Some(LOOKUP_SECONDS),
            )?;
            let latest = read_json(&path)?;
            let tag = latest["tag_name"]
                .as_str()
                .ok_or("the latest release has no tag")?;
            Ok(newer_release(tag, VERSION).then(|| Offer {
                label: tag.trim_start_matches('v').to_owned(),
            }))
        }
        Channel::Nightly => {
            let path = scratch.join("nightly.json");
            download_within(
                &format!("{REPO}/releases/download/nightly/nightly.json"),
                &path,
                Some(LOOKUP_SECONDS),
            )?;
            let nightly = read_json(&path)?;
            let commit = nightly["commit"]
                .as_str()
                .ok_or("the nightly names no commit")?;
            if commit == build {
                return Ok(None);
            }
            // Only a build that comes after this one is newer: a nightly from a rewritten
            // or older history is no update.
            let path = scratch.join("compare.json");
            download_within(
                &format!("{api}/compare/{build}...{commit}"),
                &path,
                Some(LOOKUP_SECONDS),
            )?;
            let compare = read_json(&path)?;
            let version = nightly["version"].as_str().unwrap_or(VERSION);
            Ok((compare["status"] == "ahead").then(|| Offer {
                label: format!("{version} nightly {}", short(commit)),
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lookup_starts_at_most_once_a_day() {
        assert!(due(0, 1_000_000));
        assert!(!due(1_000_000, 1_000_000 + DAY - 1));
        assert!(due(1_000_000, 1_000_000 + DAY));
        assert!(due(1_000_000, 999_999), "a clock set back counts as due");
    }

    #[test]
    fn only_commands_a_person_types_check() {
        for yes in [
            &["on"][..],
            &["status"],
            &["home"],
            &["home", "--open"],
            &["notes", "status"],
            &["repo", "add", "x"],
            &["setup", "codex"],
            &["efforts", "--all"],
        ] {
            assert!(person_command(yes), "{yes:?}");
        }
        for no in [
            &[][..],
            &["--version"],
            &["update"],
            &["update", LOOKUP_FLAG],
            &["install"],
            &["hook", "PreToolUse", "--if-active"],
            &["home", "--serve"],
            &["home", "--preview"],
            &["inbox"],
            &["home", crate::home::HANDOVER_FLAG, "4747"],
            &["effort", "save"],
            &["activate", "--status"],
            &["journal", "x"],
            &["codex-hooks"],
            &["allow", "--once", "x"],
        ] {
            assert!(!person_command(no), "{no:?}");
        }
    }

    #[test]
    fn agent_and_ci_markers_mean_nobody_is_there() {
        assert!(!marked_unattended(&|_| false));
        for name in [
            "CI",
            "CLAUDECODE",
            "CODEX_THREAD_ID",
            "ASTROLABE_NO_UPDATE_CHECK",
        ] {
            assert!(marked_unattended(&|n| n == name), "{name}");
        }
    }

    fn chain(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn a_shell_a_person_started_is_a_person() {
        assert!(person_chain(&chain(&[
            "pwsh.exe",
            "WindowsTerminal.exe",
            "explorer.exe"
        ])));
        assert!(person_chain(&chain(&[
            "-zsh",
            "login",
            "/Applications/iTerm.app/Contents/MacOS/iTerm2"
        ])));
        assert!(person_chain(&chain(&["/bin/bash", "sshd", "launchd"])));
        assert!(person_chain(&chain(&["PowerShell.EXE", "explorer.exe"])));
        assert!(person_chain(&chain(&[
            "bash.exe",
            "mintty.exe",
            "git-bash.exe"
        ])));
    }

    #[test]
    fn agents_scripts_and_git_are_not() {
        assert!(!person_chain(&[]), "an unknown chain");
        assert!(
            !person_chain(&chain(&["python3", "zsh"])),
            "not started by a shell"
        );
        assert!(!person_chain(&chain(&["bash", "claude", "zsh"])));
        assert!(!person_chain(&chain(&[
            "pwsh.exe",
            "Claude.exe",
            "explorer.exe"
        ])));
        assert!(!person_chain(&chain(&["zsh", "node", "codex"])));
        assert!(!person_chain(&chain(&["sh", "git", "zsh"])), "a git hook");
    }

    #[test]
    fn releases_compare_by_version() {
        assert!(newer_release("v0.8.0", "0.7.0"));
        assert!(newer_release("v0.7.1", "0.7.0"));
        assert!(newer_release("v1.0.0", "0.12.3"));
        assert!(!newer_release("v0.7.0", "0.7.0"));
        assert!(!newer_release("v0.6.9", "0.7.0"));
        assert!(!newer_release("nightly", "0.7.0"));
        assert!(!newer_release("v0.8.0-rc1", "0.7.0"));
    }

    #[test]
    fn a_cached_offer_is_asked_until_declined_and_lookups_wait_a_day() {
        let t = 5_000_000;
        let empty = Cache {
            build: "abc".into(),
            ..Cache::default()
        };
        let (next, step) = decide(&empty, t);
        assert_eq!(step, Step::Look);
        let looked = next.expect("starting a lookup records the attempt");
        assert_eq!(looked.attempted, t);
        assert_eq!(
            decide(&looked, t + 60),
            (None, Step::Nothing),
            "a concurrent start stays quiet"
        );

        let offered = Cache {
            offer: Some(Offer {
                label: "0.8.0".into(),
            }),
            ..looked.clone()
        };
        assert_eq!(
            decide(&offered, t + 60).1,
            Step::Ask(Offer {
                label: "0.8.0".into()
            })
        );
        let declined = Cache {
            declined: Some("0.8.0".into()),
            ..offered.clone()
        };
        assert_eq!(decide(&declined, t + 60).1, Step::Nothing);
        assert_eq!(
            decide(&declined, t + DAY).1,
            Step::Look,
            "the next day's lookup still runs"
        );
        let newer = Cache {
            offer: Some(Offer {
                label: "0.8.1".into(),
            }),
            ..declined
        };
        assert_eq!(
            decide(&newer, t + DAY).1,
            Step::Ask(Offer {
                label: "0.8.1".into()
            })
        );
    }

    #[test]
    fn a_cache_from_another_build_reads_as_empty() {
        let dir =
            std::env::temp_dir().join(format!("astrolabe-offer-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cache = Cache {
            build: "old".into(),
            attempted: 7,
            offer: Some(Offer {
                label: "0.8.0".into(),
            }),
            declined: None,
        };
        write(&dir, &cache);
        assert_eq!(read(&dir, "old"), cache);
        assert_eq!(
            read(&dir, "new"),
            Cache {
                build: "new".into(),
                ..Cache::default()
            }
        );
        let seen = locked(&dir, "old", |c| (Some(Cache { attempted: 9, ..c }), ())).is_some();
        assert!(seen);
        assert_eq!(read(&dir, "old").attempted, 9);
        std::fs::write(dir.join(CACHE), "not json").unwrap();
        assert_eq!(read(&dir, "old").attempted, 0, "a broken cache is no news");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
