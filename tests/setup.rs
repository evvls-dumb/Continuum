use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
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
        let path = fs::canonicalize(root.path()).unwrap();
        Self {
            _temp: root,
            root: path,
        }
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_continuum"))
            .args(args)
            .env("HOME", self.root())
            .env("USERPROFILE", self.root())
            .env("LOCALAPPDATA", self.root())
            .env("ProgramFiles", self.root())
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&config, fs::Permissions::from_mode(0o640)).unwrap();
    }
    success(fixture.run(&["setup", "--all", "--dry-run"]));
    assert_eq!(fs::read_to_string(&config).unwrap(), unrelated);
    assert!(!skill.exists());
    let stdout = success(fixture.run(&["setup", "--all"]));
    assert!(stdout.contains("Backup saved"));
    let backup = fs::read_dir(&config_dir)
        .unwrap()
        .map(|entry| entry.unwrap())
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".continuum-backup-")
        })
        .unwrap()
        .path();
    assert_eq!(fs::read_to_string(&backup).unwrap(), unrelated);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for path in [&config, &backup, &skill] {
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
    #[cfg(windows)]
    for path in [&config, &backup, &skill] {
        let path = path.to_str().unwrap();
        let path = path.strip_prefix(r"\\?\").unwrap_or(path);
        success(
            Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    r"
                $ErrorActionPreference = 'Stop'
                $acl = [IO.File]::GetAccessControl($env:CONTINUUM_ACL_TEST_FILE)
                $rules = $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])
                $sids = @($rules | ForEach-Object { $_.IdentityReference.Value })
                if (!$acl.AreAccessRulesProtected -or $sids.Count -ne 2 -or
                    $sids -notcontains 'S-1-3-4' -or $sids -notcontains 'S-1-5-18') {
                    throw 'expected a protected access list for the owner and Local System'
                }
            ",
                ])
                .env("CONTINUUM_ACL_TEST_FILE", path)
                .output()
                .unwrap(),
        );
    }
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
        !project
            .join(".agents/skills/continuum/.continuum-install.json")
            .exists()
    );
    assert_eq!(
        fs::read_dir(fixture.root().join(".continuum/installations"))
            .unwrap()
            .count(),
        2
    );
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

#[test]
fn registers_additional_clients_and_removes_only_owned_entries() {
    let fixture = Fixture::new();
    let project = fixture.root().join("client project");
    fs::create_dir(&project).unwrap();
    for (agent, user_file, project_file) in [
        (
            "antigravity",
            ".gemini/config/mcp_config.json",
            Some(".agents/mcp_config.json"),
        ),
        ("cursor", ".cursor/mcp.json", Some(".cursor/mcp.json")),
        (
            "gemini-cli",
            ".gemini/settings.json",
            Some(".gemini/settings.json"),
        ),
        ("copilot", ".copilot/mcp-config.json", None),
    ] {
        let user = fixture.root().join(user_file);
        for (file, scope_args) in std::iter::once((user.clone(), vec!["--scope", "user"])).chain(
            project_file.map(|path| {
                (
                    project.join(path),
                    vec![
                        "--scope",
                        "project",
                        "--project-dir",
                        project.to_str().unwrap(),
                    ],
                )
            }),
        ) {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            let original = br#"{"setting":true,"mcpServers":{"other":{"command":"existing"}}}"#;
            fs::write(&file, original).unwrap();
            let mut args = vec!["setup", "--agent", agent];
            args.extend(scope_args);
            args.push("--dry-run");
            success(fixture.run(&args));
            assert_eq!(fs::read(&file).unwrap(), original);
            args.pop();
            success(fixture.run(&args));
            let configured: serde_json::Value =
                serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            let entry = &configured["mcpServers"]["continuum"];
            assert_eq!(entry["args"], serde_json::json!(["serve"]));
            assert!(Path::new(entry["command"].as_str().unwrap()).is_absolute());
            if agent == "copilot" {
                assert_eq!(entry["type"], "local");
                assert_eq!(entry["tools"], serde_json::json!(["*"]));
            }
            args[0] = "uninstall";
            success(fixture.run(&args));
            let uninstalled: serde_json::Value =
                serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
            assert_eq!(
                uninstalled,
                serde_json::from_slice::<serde_json::Value>(original).unwrap()
            );
        }
    }
    let unsupported = fixture.run(&[
        "setup",
        "--agent",
        "copilot",
        "--scope",
        "project",
        "--project-dir",
        project.to_str().unwrap(),
    ]);
    assert!(!unsupported.status.success());
    assert!(!project.join(".mcp.json").exists());
}

#[test]
fn project_setup_preserves_registration_claimed_only_by_a_legacy_receipt() {
    let fixture = Fixture::new();
    let project = fixture.root().join("legacy");
    let skill = project.join(".agents/skills/continuum");
    let config = project.join(".codex/config.toml");
    fs::create_dir_all(&skill).unwrap();
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let contents = b"[mcp_servers.continuum]\ncommand = 'existing'\nargs = ['serve']\n";
    fs::write(&config, contents).unwrap();
    fs::write(
        skill.join(".continuum-install.json"),
        br#"{"registration":"existing","skills":{}}"#,
    )
    .unwrap();
    let project = project.to_str().unwrap();
    success(fixture.run(&[
        "uninstall",
        "--scope",
        "project",
        "--project-dir",
        project,
        "--agent",
        "codex",
    ]));
    assert_eq!(fs::read(&config).unwrap(), contents);
    assert!(
        !fixture
            .run(&[
                "setup",
                "--scope",
                "project",
                "--project-dir",
                project,
                "--agent",
                "codex"
            ])
            .status
            .success()
    );
    assert_eq!(fs::read(&config).unwrap(), contents);
}

#[cfg(unix)]
#[test]
fn linked_configuration_directory_is_rejected() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let project = fixture.root().join("project");
    let other = fixture.root().join("other");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&other).unwrap();
    symlink(&other, project.join(".codex")).unwrap();
    let output = fixture.run(&[
        "setup",
        "--scope",
        "project",
        "--project-dir",
        project.to_str().unwrap(),
        "--agent",
        "codex",
    ]);
    assert!(!output.status.success());
    assert_eq!(fs::read_dir(other).unwrap().count(), 0);
}
