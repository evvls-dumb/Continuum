use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("bin")).unwrap();
        for name in ["claude", "codex"] {
            let name = if cfg!(windows) {
                format!("{name}.exe")
            } else {
                name.to_owned()
            };
            let target = root.path().join("bin").join(name);
            #[cfg(windows)]
            fs::copy(env!("CARGO_BIN_EXE_continuum"), target).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::write(&target, b"#!/bin/sh\nexit 0\n").unwrap();
                fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        Self { root }
    }

    fn root(&self) -> &Path {
        self.root.path()
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_continuum"))
            .args(args)
            .env("HOME", self.root())
            .env("USERPROFILE", self.root())
            .env("PATH", self.root().join("bin"))
            .env("CODEX_HOME", self.root().join("codex config"))
            .env("CLAUDE_CONFIG_DIR", self.root().join("claude config"))
            .current_dir(self.root())
            .output()
            .unwrap()
    }
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn isolated_install_update_and_remove_preserving_user_files() {
    let fixture = Fixture::new();
    let config_dir = fixture.root().join("codex config");
    let config = config_dir.join("config.toml");
    let skill = fixture.root().join(".agents/skills/continuum/SKILL.md");
    fs::create_dir(&config_dir).unwrap();
    let unrelated = "# keep this comment\n[mcp_servers.other]\ncommand = 'elsewhere'\n";
    fs::write(&config, unrelated).unwrap();
    success(fixture.run(&["setup", "--all", "--dry-run"]));
    assert_eq!(fs::read_to_string(&config).unwrap(), unrelated);
    assert!(!skill.exists());
    let stdout = success(fixture.run(&["setup", "--all"]));
    assert!(stdout.contains("Backup saved"));
    let text = fs::read_to_string(&config).unwrap();
    assert!(text.starts_with(unrelated.trim_end()));
    assert!(text.contains("[mcp_servers.continuum]"));
    assert!(skill.exists());
    let claude_path = fixture.root().join("claude config/.claude.json");
    let claude: serde_json::Value =
        serde_json::from_slice(&fs::read(claude_path).unwrap()).unwrap();
    assert_eq!(claude["mcpServers"]["continuum"]["args"][0], "serve");
    let repeated = success(fixture.run(&["setup", "--all"]));
    assert!(!repeated.contains("Backup saved"));
    fs::write(&skill, "user edited").unwrap();
    let stdout = success(fixture.run(&["uninstall", "--all"]));
    assert!(stdout.contains("Preserved user-managed"));
    assert_eq!(fs::read_to_string(&skill).unwrap(), "user edited");
    let text = fs::read_to_string(&config).unwrap();
    assert!(text.contains("[mcp_servers.other]"));
    assert!(!text.contains("[mcp_servers.continuum]"));
}

#[test]
fn project_install_conflicts_and_malformed_settings_are_preserved() {
    let fixture = Fixture::new();
    let project = fixture.root().join("project with spaces");
    fs::create_dir(&project).unwrap();
    let project_arg = project.to_str().unwrap();
    let arguments = [
        "setup",
        "--scope",
        "project",
        "--project-dir",
        project_arg,
        "--all",
    ];
    let cfg = project.join(".mcp.json");
    fs::write(&cfg, b"{ malformed").unwrap();
    let output = fixture.run(&arguments);
    assert!(!output.status.success());
    assert_eq!(fs::read(&cfg).unwrap(), b"{ malformed");
    assert!(!project.join(".codex/config.toml").exists());
    let conflict = b"{\"mcpServers\":{\"continuum\":{\"command\":\"unrelated\"}}}";
    fs::write(&cfg, conflict).unwrap();
    let output = fixture.run(&arguments);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("conflicting"));
    assert_eq!(fs::read(&cfg).unwrap(), conflict);
    fs::write(&cfg, b"{\"custom\":true}").unwrap();
    success(fixture.run(&arguments));
    assert!(
        project
            .join(".agents/skills/continuum/agents/openai.yaml")
            .is_file()
    );
    assert!(project.join(".claude/skills/continuum/SKILL.md").is_file());
    assert!(
        fs::read_to_string(&cfg)
            .unwrap()
            .contains("\"custom\": true")
    );
    success(fixture.run(&[
        "uninstall",
        "--scope",
        "project",
        "--project-dir",
        project_arg,
        "--all",
    ]));
    assert!(
        fs::read_to_string(&cfg)
            .unwrap()
            .contains("\"custom\": true")
    );
}
