//! Client detection and configuration for the Continuum CLI and installer.

mod config;
#[cfg(unix)]
#[path = "fs_guard/unix.rs"]
mod fs_guard;
#[cfg(windows)]
#[path = "fs_guard/windows.rs"]
mod fs_guard;
mod transaction;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use self::{config::Config, transaction::Edit};

/// Coding clients with a Continuum setup adapter.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum Agent {
    ClaudeCode,
    Codex,
    Antigravity,
    Cursor,
    GeminiCli,
    Copilot,
}

impl Agent {
    /// Clients in installer menu order.
    pub const ALL: [Self; 6] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::Antigravity,
        Self::Cursor,
        Self::GeminiCli,
        Self::Copilot,
    ];

    /// The client name shown to users.
    pub fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Cursor => "Cursor",
            Self::GeminiCli => "Gemini CLI",
            Self::Copilot => "GitHub Copilot CLI",
        }
    }

    fn installed(self) -> bool {
        let commands: &[&str] = match self {
            Self::ClaudeCode => &["claude"],
            Self::Codex => &["codex"],
            Self::Antigravity => &["agy", "antigravity"],
            Self::Cursor => &["cursor", "cursor-agent"],
            Self::GeminiCli => &["gemini"],
            Self::Copilot => &["copilot"],
        };
        commands.iter().any(|name| which::which(name).is_ok())
    }

    fn detected(self, environment: &Environment) -> bool {
        self.installed()
            || environment.location(self, Scope::User).config.is_file()
            || desktop_detected(self, &environment.home)
    }

    fn supports(self, scope: Scope) -> bool {
        self != Self::Copilot || matches!(scope, Scope::User)
    }

    fn skills(self) -> &'static [(&'static str, &'static [u8])] {
        const ALL: [(&str, &[u8]); 3] = [
            (
                "SKILL.md",
                include_bytes!("../../skills/continuum/SKILL.md"),
            ),
            (
                "references/workflows.md",
                include_bytes!("../../skills/continuum/references/workflows.md"),
            ),
            (
                "agents/openai.yaml",
                include_bytes!("../../skills/continuum/agents/openai.yaml"),
            ),
        ];
        match self {
            Self::ClaudeCode => &ALL[..2],
            Self::Codex => &ALL,
            _ => &[],
        }
    }
}

fn desktop_detected(agent: Agent, home: &Path) -> bool {
    let name = match agent {
        Agent::Antigravity => "Antigravity",
        Agent::Codex => "Codex",
        Agent::Cursor => "Cursor",
        _ => return false,
    };
    #[cfg(target_os = "macos")]
    {
        let app = format!("{name}.app");
        Path::new("/Applications").join(&app).is_dir()
            || home.join("Applications").join(app).is_dir()
    }
    #[cfg(target_os = "linux")]
    {
        let entry = format!("{}.desktop", name.to_ascii_lowercase());
        [
            PathBuf::from("/usr/share/applications"),
            PathBuf::from("/usr/local/share/applications"),
            home.join(".local/share/applications"),
        ]
        .iter()
        .any(|directory| directory.join(&entry).is_file())
    }
    #[cfg(windows)]
    {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Local"));
        let install = format!("{name}/{name}.exe");
        let programs = local.join("Programs");
        (agent == Agent::Codex && programs.join("OpenAI/Codex/bin/codex.exe").is_file())
            || programs.join(&install).is_file()
            || std::env::var_os("ProgramFiles")
                .is_some_and(|directory| PathBuf::from(directory).join(&install).is_file())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (name, home);
        false
    }
}

#[derive(Clone, Copy, Default, ValueEnum)]
enum Scope {
    #[default]
    User,
    Project,
}

#[derive(Args)]
pub(crate) struct Options {
    /// Select one coding agent.
    #[arg(long, conflicts_with = "all")]
    agent: Option<Agent>,
    /// Select all detected coding agents.
    #[arg(long)]
    all: bool,
    /// Install for the current user or in the selected project directory.
    #[arg(long, value_enum, default_value = "user")]
    scope: Scope,
    /// Select the project directory (defaults to the current directory).
    #[arg(long, requires = "scope")]
    project_dir: Option<PathBuf>,
    /// Inspect and print planned changes without writing files.
    #[arg(long)]
    dry_run: bool,
}

struct Location {
    config: PathBuf,
    skill: Option<PathBuf>,
    receipt: PathBuf,
}

struct Environment {
    home: PathBuf,
    claude: Option<PathBuf>,
    codex: PathBuf,
    project: PathBuf,
}

impl Environment {
    fn load(project: Option<PathBuf>) -> Result<Self, String> {
        if cfg!(windows) && std::env::var_os("USERPROFILE").is_none() {
            return Err("USERPROFILE is unavailable".into());
        }
        #[allow(deprecated)] // Resolves the OS home, matching the client discovery locations.
        let home =
            std::env::home_dir().ok_or("could not resolve the current user's home directory")?;
        if !home.is_absolute() {
            return Err("the home directory must be an absolute path".into());
        }
        let project = project
            .map_or_else(std::env::current_dir, Ok)
            .map_err(|error| error.to_string())?;
        if !project.is_dir() {
            return Err("project directory must exist".into());
        }
        Ok(Self {
            claude: std::env::var_os("CLAUDE_CONFIG_DIR")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .map(std::path::absolute)
                .transpose()
                .map_err(|error| error.to_string())?,
            codex: std::env::var_os("CODEX_HOME")
                .filter(|value| !value.is_empty())
                .map_or_else(
                    || Ok(home.join(".codex")),
                    |path| std::path::absolute(PathBuf::from(path)),
                )
                .map_err(|error| error.to_string())?,
            home,
            project: std::path::absolute(project).map_err(|error| error.to_string())?,
        })
    }

    fn receipt_directory(&self) -> PathBuf {
        self.home.join(".continuum/installations")
    }

    fn validate_project(&mut self) -> Result<(), String> {
        let project = fs_guard::Directory::open(&self.project, false).map_err(|error| {
            format!(
                "could not open project directory {:?}: {error}",
                self.project
            )
        })?;
        // Project contents must never include the directory that establishes ownership.
        for state_parent in self.receipt_directory().ancestors() {
            match fs_guard::Directory::open(state_parent, false) {
                Ok(parent)
                    if project
                        .same_as(&parent)
                        .map_err(|error| error.to_string())? =>
                {
                    return Err(
                        "project directory must not contain Continuum’s user installation state"
                            .into(),
                    );
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(format!(
                        "could not resolve installation state at {state_parent:?}: {error}"
                    ));
                }
            }
        }
        self.project = self.project.components().collect();
        Ok(())
    }

    fn location(&self, agent: Agent, scope: Scope) -> Location {
        let (config, base) = match (agent, scope) {
            (Agent::ClaudeCode, Scope::User) => (
                self.claude
                    .as_deref()
                    .unwrap_or(&self.home)
                    .join(".claude.json"),
                Some(
                    self.claude
                        .clone()
                        .unwrap_or_else(|| self.home.join(".claude")),
                ),
            ),
            (Agent::ClaudeCode, Scope::Project) => (
                self.project.join(".mcp.json"),
                Some(self.project.join(".claude")),
            ),
            (Agent::Codex, Scope::User) => (
                self.codex.join("config.toml"),
                Some(self.home.join(".agents")),
            ),
            (Agent::Codex, Scope::Project) => (
                self.project.join(".codex/config.toml"),
                Some(self.project.join(".agents")),
            ),
            (Agent::Antigravity, Scope::User) => {
                (self.home.join(".gemini/config/mcp_config.json"), None)
            }
            (Agent::Antigravity, Scope::Project) => {
                (self.project.join(".agents/mcp_config.json"), None)
            }
            (Agent::Cursor, scope) => (self.scope_root(scope).join(".cursor/mcp.json"), None),
            (Agent::GeminiCli, scope) => {
                (self.scope_root(scope).join(".gemini/settings.json"), None)
            }
            (Agent::Copilot, _) => (self.home.join(".copilot/mcp-config.json"), None),
        };
        let skill = base.map(|base| base.join("skills/continuum"));
        let receipt = match (scope, &skill) {
            (Scope::User, Some(skill)) => skill.join(".continuum-install.json"),
            _ => {
                let mut digest = Sha256::new();
                digest.update(agent.name());
                digest.update([0]);
                match scope {
                    Scope::Project => digest.update(self.project.as_os_str().as_encoded_bytes()),
                    Scope::User => {
                        digest.update([0]);
                        digest.update(config.as_os_str().as_encoded_bytes());
                    }
                }
                self.receipt_directory().join(format!(
                    "{}.json",
                    URL_SAFE_NO_PAD.encode(digest.finalize())
                ))
            }
        };
        Location {
            config,
            skill,
            receipt,
        }
    }

    fn scope_root(&self, scope: Scope) -> &std::path::Path {
        match scope {
            Scope::User => &self.home,
            Scope::Project => &self.project,
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Receipt {
    registration: Option<String>,
    skills: BTreeMap<String, String>,
}

pub(crate) fn change(options: Options, uninstall: bool) -> Result<(), String> {
    if options.project_dir.is_some() && matches!(options.scope, Scope::User) {
        return Err("--project-dir requires --scope project".into());
    }
    let mut environment = Environment::load(options.project_dir)?;
    if matches!(options.scope, Scope::Project) {
        environment.validate_project()?;
    }
    let exe = executable()?;
    if let Some(agent) = options.agent
        && !agent.supports(options.scope)
    {
        return Err(format!("{} setup is available in user scope", agent.name()));
    }
    let selected: Vec<_> = Agent::ALL
        .into_iter()
        .filter(|agent| {
            agent.supports(options.scope)
                && options
                    .agent
                    .map_or(uninstall || agent.detected(&environment), |selected| {
                        selected == *agent
                    })
        })
        .collect();
    if selected.is_empty() {
        return Err(
            "no supported client was detected; use --agent to select a client explicitly".into(),
        );
    }
    let run = Registration {
        scope: options.scope,
        dry_run: options.dry_run,
        uninstall,
    };
    apply_changes(&environment, &selected, &exe, run)
}

/// Detect supported clients from their commands, profiles, and common desktop locations.
pub fn detect_user_clients() -> Result<Vec<Agent>, String> {
    let environment = Environment::load(None)?;
    Ok(Agent::ALL
        .into_iter()
        .filter(|agent| agent.detected(&environment))
        .collect())
}

/// Register an installed Continuum executable for the selected clients in user scope.
pub fn register_user_clients(executable: &Path, agents: &[Agent]) -> Result<(), String> {
    let environment = Environment::load(None)?;
    let executable = std::path::absolute(executable).map_err(|error| error.to_string())?;
    let executable = executable
        .to_str()
        .ok_or("the Continuum executable path must be representable as UTF-8")?;
    let selected: Vec<_> = Agent::ALL
        .into_iter()
        .filter(|agent| agents.contains(agent))
        .collect();
    let run = Registration {
        scope: Scope::User,
        dry_run: false,
        uninstall: false,
    };
    apply_changes(&environment, &selected, executable, run)
}

struct Registration {
    scope: Scope,
    dry_run: bool,
    uninstall: bool,
}

fn apply_changes(
    environment: &Environment,
    selected: &[Agent],
    exe: &str,
    run: Registration,
) -> Result<(), String> {
    let Registration {
        scope,
        dry_run,
        uninstall,
    } = run;
    let mut locks = Vec::new();
    let mut edits = Vec::new();
    let mut planned = Vec::new();
    for &agent in selected {
        let location = environment.location(agent, scope);
        if uninstall && transaction::read(&location.receipt)?.is_none() {
            println!(
                "{} has no Continuum installation receipt in the selected scope.",
                agent.name()
            );
            continue;
        }
        if !dry_run {
            locks.push(transaction::lock(&location.config.with_extension(
                format!(
                "{}.continuum.lock",
                location.config.extension().unwrap_or_default().to_string_lossy()
            ),
            ))?);
        }
        let preserved = plan_edits(agent, &location, exe, uninstall, &mut edits)
            .map_err(|error| format!("{}: {error}", agent.name()))?;
        planned.push((agent, preserved));
    }
    if dry_run {
        for edit in edits.iter().filter(|edit| edit.before != edit.after) {
            println!(
                "Would {} {:?}",
                if edit.after.is_none() {
                    "remove"
                } else {
                    "write"
                },
                edit.path
            );
        }
    } else {
        for backup in transaction::commit(&edits)? {
            println!("Backup saved to {backup:?}");
        }
        for edit in edits {
            if transaction::read(&edit.path)? != edit.after {
                return Err(format!(
                    "post-install verification failed for {:?}",
                    edit.path
                ));
            }
        }
    }
    for (agent, preserved) in planned {
        if !dry_run {
            if uninstall {
                println!("{} uninstall complete.", agent.name());
            } else {
                println!(
                    "{} MCP registration{} verified. Restart the client to use Continuum.",
                    agent.name(),
                    if agent.skills().is_empty() {
                        ""
                    } else {
                        " and skill"
                    }
                );
            }
        }
        for path in preserved {
            println!("Preserved user-managed file or registration at {path}");
        }
    }
    Ok(())
}

fn executable() -> Result<String, String> {
    std::env::current_exe()
        .map_err(|error| format!("could not resolve Continuum executable: {error}"))?
        .into_os_string()
        .into_string()
        .map_err(|_| "the Continuum executable path must be representable as UTF-8".into())
}

fn hash(bytes: &[u8]) -> String {
    use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
    STANDARD_NO_PAD.encode(Sha256::digest(bytes))
}

fn plan_edits(
    agent: Agent,
    location: &Location,
    exe: &str,
    uninstall: bool,
    edits: &mut Vec<Edit>,
) -> Result<Vec<String>, String> {
    let receipt_path = location.receipt.clone();
    let installed = transaction::read(&receipt_path)?;
    if uninstall && installed.is_none() {
        return Ok(Vec::new());
    }
    let mut receipt: Receipt = installed
        .as_deref()
        .map_or_else(|| Ok(Receipt::default()), serde_json::from_slice)
        .map_err(|_| format!("invalid Continuum installation receipt in {receipt_path:?}"))?;
    let before_config = transaction::read(&location.config)?;
    let mut config = Config::read(agent, before_config.as_deref(), &location.config)?;
    let mut preserved = Vec::new();
    let mut changed = false;
    if uninstall {
        if receipt
            .registration
            .as_ref()
            .is_some_and(|owned| config.matches(owned))
        {
            config.remove();
            changed = true;
        } else if config.contains_registration() {
            preserved.push(format!("{:?}", location.config));
        }
    } else if !config.contains_registration() {
        config.install(exe)?;
        changed = true;
        receipt.registration = Some(exe.into());
    } else if !config.matches(exe) {
        if receipt
            .registration
            .as_ref()
            .is_some_and(|old| config.matches(old))
        {
            config.install(exe)?;
            changed = true;
            receipt.registration = Some(exe.into());
        } else {
            return Err(format!(
                "a conflicting Continuum registration exists in {:?}; resolve it before setup",
                location.config
            ));
        }
    }
    if changed {
        let after = config.to_bytes()?;
        let verified = Config::read(agent, Some(&after), &location.config)?;
        if if uninstall {
            verified.contains_registration()
        } else {
            !verified.matches(exe)
        } {
            return Err("could not verify serialized MCP registration".into());
        }
        edits.push(Edit {
            path: location.config.clone(),
            before: before_config,
            after: Some(after),
            backup: true,
        });
    }
    for &(file, contents) in agent.skills() {
        let path = location
            .skill
            .as_ref()
            .expect("skill location for agent")
            .join(file);
        let before = transaction::read(&path)?;
        let owned = before
            .as_ref()
            .is_some_and(|bytes| receipt.skills.get(file) == Some(&hash(bytes)));
        if uninstall {
            if owned {
                edits.push(Edit {
                    path,
                    before,
                    after: None,
                    backup: false,
                });
            } else if before.is_some() {
                preserved.push(format!("{path:?}"));
            }
        } else if before.as_deref() != Some(contents) {
            if before.is_some() && !owned {
                return Err(format!(
                    "skill file was modified or pre-existed at {path:?}; preserve or move it before setup"
                ));
            }
            receipt.skills.insert(file.into(), hash(contents));
            edits.push(Edit {
                path,
                before,
                after: Some(contents.to_vec()),
                backup: false,
            });
        }
    }
    let next = if uninstall {
        None
    } else {
        Some(
            serde_json::to_vec_pretty(&receipt)
                .map_err(|_| "could not serialize installation receipt")?,
        )
    };
    edits.push(Edit {
        path: receipt_path,
        before: installed,
        after: next,
        backup: false,
    });
    Ok(preserved)
}

pub(crate) fn diagnose() -> Result<(), String> {
    let environment = Environment::load(None)?;
    let exe = executable()?;
    for agent in Agent::ALL {
        println!(
            "{} {}",
            agent.name(),
            if agent.detected(&environment) {
                "detected"
            } else {
                "unavailable"
            }
        );
        for scope in [Scope::User, Scope::Project]
            .into_iter()
            .filter(|&scope| agent.supports(scope))
        {
            let location = environment.location(agent, scope);
            let registration = match transaction::read(&location.config)
                .and_then(|bytes| Config::read(agent, bytes.as_deref(), &location.config))
            {
                Ok(config) if config.matches(&exe) => "matches this executable".into(),
                Ok(config) if config.contains_registration() => {
                    "stale, customized, or conflicting".into()
                }
                Ok(_) => "missing".into(),
                Err(error) => error,
            };
            let files = agent.skills();
            let matching = files
                .iter()
                .filter(|(file, contents)| {
                    let skill = location.skill.as_ref().expect("skill location for agent");
                    transaction::read(&skill.join(file))
                        .ok()
                        .flatten()
                        .as_deref()
                        == Some(*contents)
                })
                .count();
            print!(
                "  {} scope · {}",
                if matches!(scope, Scope::User) {
                    "User"
                } else {
                    "Project"
                },
                registration
            );
            if !files.is_empty() {
                print!(" · {matching} of {} bundled skill files match", files.len());
            }
            println!();
        }
    }
    Ok(())
}
