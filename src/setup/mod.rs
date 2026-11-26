mod config;
mod transaction;

use std::{collections::BTreeMap, fs, path::PathBuf};

use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use self::{config::Config, transaction::Edit};

#[derive(Clone, Copy, Eq, PartialEq, ValueEnum)]
pub(crate) enum Agent {
    ClaudeCode,
    Codex,
}

impl Agent {
    const ALL: [Self; 2] = [Self::ClaudeCode, Self::Codex];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    fn installed(self) -> bool {
        which::which(match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
        })
        .is_ok()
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
        }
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
    skill: PathBuf,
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

    fn location(&self, agent: Agent, scope: Scope) -> Location {
        let (config, base) = match (agent, scope) {
            (Agent::ClaudeCode, Scope::User) => (
                self.claude
                    .as_deref()
                    .unwrap_or(&self.home)
                    .join(".claude.json"),
                self.claude
                    .clone()
                    .unwrap_or_else(|| self.home.join(".claude")),
            ),
            (Agent::ClaudeCode, Scope::Project) => {
                (self.project.join(".mcp.json"), self.project.join(".claude"))
            }
            (Agent::Codex, Scope::User) => {
                (self.codex.join("config.toml"), self.home.join(".agents"))
            }
            (Agent::Codex, Scope::Project) => (
                self.project.join(".codex/config.toml"),
                self.project.join(".agents"),
            ),
        };
        Location {
            config,
            skill: base.join("skills/continuum"),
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
    let environment = Environment::load(options.project_dir)?;
    let exe = executable()?;
    let selected: Vec<_> = Agent::ALL
        .into_iter()
        .filter(|agent| {
            options
                .agent
                .map_or(uninstall || agent.installed(), |selected| {
                    selected == *agent
                })
        })
        .collect();
    if selected.is_empty() {
        return Err(
            "no supported client CLI was found on PATH; install Claude Code or Codex and retry"
                .into(),
        );
    }
    let mut locks = Vec::new();
    let mut edits = Vec::new();
    let mut planned = Vec::new();
    for agent in selected {
        if !uninstall && !agent.installed() {
            return Err(format!("{} CLI was not found on PATH", agent.name()));
        }
        let location = environment.location(agent, options.scope);
        if uninstall
            && transaction::read(&location.skill.join(".continuum-install.json"))?.is_none()
        {
            println!(
                "{} has no Continuum installation receipt in the selected scope.",
                agent.name()
            );
            continue;
        }
        if !options.dry_run {
            locks.push(transaction::lock(&location.config.with_extension(
                format!(
                "{}.continuum.lock",
                location.config.extension().unwrap_or_default().to_string_lossy()
            ),
            ))?);
        }
        let preserved = plan_edits(agent, &location, &exe, uninstall, &mut edits)
            .map_err(|error| format!("{}: {error}", agent.name()))?;
        planned.push((agent, location, preserved));
    }
    if options.dry_run {
        for edit in edits.iter().filter(|edit| edit.before != edit.after) {
            println!(
                "Would {} {}",
                if edit.after.is_none() {
                    "remove"
                } else {
                    "write"
                },
                edit.path.display()
            );
        }
    } else {
        for backup in transaction::commit(&edits)? {
            println!("Backup saved to {}", backup.display());
        }
        for edit in edits {
            if transaction::read(&edit.path)? != edit.after {
                return Err(format!(
                    "post-install verification failed for {}",
                    edit.path.display()
                ));
            }
        }
    }
    for (agent, location, preserved) in planned {
        if !options.dry_run {
            if uninstall {
                for subdir in ["agents", "references", ""] {
                    let _ = fs::remove_dir(location.skill.join(subdir));
                }
                println!("{} uninstall complete.", agent.name());
            } else {
                println!(
                    "{} MCP registration and skill verified. Restart the client to use them.",
                    agent.name()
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
    let receipt_path = location.skill.join(".continuum-install.json");
    let installed = transaction::read(&receipt_path)?;
    if uninstall && installed.is_none() {
        return Ok(Vec::new());
    }
    let mut receipt: Receipt = installed
        .as_deref()
        .map_or_else(|| Ok(Receipt::default()), serde_json::from_slice)
        .map_err(|_| {
            format!(
                "invalid Continuum installation receipt in {}",
                receipt_path.display()
            )
        })?;
    let before_config = transaction::read(&location.config)?;
    let mut config = Config::read(agent, before_config.as_deref(), &location.config)?;
    let mut preserved = Vec::new();
    let mut changed = false;
    if uninstall {
        if let Some(owned) = &receipt.registration {
            if config.matches(owned) {
                config.remove();
                changed = true;
            } else if config.contains_registration() {
                preserved.push(location.config.display().to_string());
            }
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
                "a conflicting Continuum registration exists in {}; resolve it before setup",
                location.config.display()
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
        let path = location.skill.join(file);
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
                preserved.push(path.display().to_string());
            }
        } else if before.as_deref() != Some(contents) {
            if before.is_some() && !owned {
                return Err(format!(
                    "skill file was modified or pre-existed at {}; preserve or move it before setup",
                    path.display()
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
            "{} CLI {}",
            agent.name(),
            if agent.installed() {
                "detected"
            } else {
                "unavailable"
            }
        );
        for scope in [Scope::User, Scope::Project] {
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
                    transaction::read(&location.skill.join(file))
                        .ok()
                        .flatten()
                        .as_deref()
                        == Some(*contents)
                })
                .count();
            println!(
                "  {} scope · {} · {} of {} bundled skill files match",
                if matches!(scope, Scope::User) {
                    "User"
                } else {
                    "Project"
                },
                registration,
                matching,
                files.len()
            );
        }
    }
    Ok(())
}
