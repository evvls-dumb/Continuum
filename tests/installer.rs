use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        fs::create_dir(root.join("commands")).unwrap();
        Self { _temp: temp, root }
    }

    fn run(&self, args: &[&str], input: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_continuum-install"))
            .arg("--bin-dir")
            .arg(self.root.join("installed tools"))
            .args(args)
            .current_dir(&self.root)
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("LOCALAPPDATA", &self.root)
            .env("ProgramFiles", &self.root)
            .env("CODEX_HOME", self.root.join(".codex"))
            .env("CLAUDE_CONFIG_DIR", self.root.join(".claude"))
            .env("PATH", self.root.join("commands"))
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn binary(&self) -> PathBuf {
        self.root.join("installed tools").join(if cfg!(windows) {
            "continuum.exe"
        } else {
            "continuum"
        })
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

fn registration(file: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
}

#[test]
fn enter_installs_detected_client_and_preserves_existing_settings() {
    let fixture = Fixture::new();
    let cursor = fixture.root.join(".cursor/mcp.json");
    fs::create_dir(cursor.parent().unwrap()).unwrap();
    fs::write(&cursor, br#"{"mcpServers":{"other":{"command":"keep"}}}"#).unwrap();
    let output = success(fixture.run(&[], "\n"));
    assert!(output.contains("Continuum installer"));
    assert!(output.contains("[x] 4. Cursor"));
    let config = registration(&cursor);
    assert_eq!(config["mcpServers"]["other"]["command"], "keep");
    assert_eq!(config["mcpServers"]["continuum"]["args"][0], "serve");
    assert_eq!(
        Path::new(
            config["mcpServers"]["continuum"]["command"]
                .as_str()
                .unwrap()
        ),
        fixture.binary()
    );
    assert!(
        Command::new(fixture.binary())
            .arg("--version")
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn picker_retries_invalid_input_and_cancel_writes_nothing() {
    let fixture = Fixture::new();
    let version = success(fixture.run(&["--version"], ""));
    assert!(version.starts_with("continuum-install "));
    let output = success(fixture.run(&[], "99\nq\n"));
    assert!(output.contains("Enter numbers from 1 to"));
    assert!(output.contains("Installation cancelled"));
    assert!(!fixture.binary().parent().unwrap().exists());
    assert!(!fixture.root.join(".continuum").exists());
}

#[test]
fn selection_and_replacement_apply_only_after_explicit_choice() {
    let fixture = Fixture::new();
    let binary = fixture.binary();
    fs::create_dir(binary.parent().unwrap()).unwrap();
    fs::write(&binary, b"existing file").unwrap();
    let refused = fixture.run(&["--binary-only"], "");
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--replace"));
    assert_eq!(fs::read(&binary).unwrap(), b"existing file");

    success(fixture.run(&["--replace"], "3, 5\n"));
    for file in [".gemini/config/mcp_config.json", ".gemini/settings.json"] {
        let config = registration(&fixture.root.join(file));
        assert_eq!(
            Path::new(
                config["mcpServers"]["continuum"]["command"]
                    .as_str()
                    .unwrap()
            ),
            binary
        );
    }
    assert!(!fixture.root.join(".cursor/mcp.json").exists());
    let output = success(fixture.run(&["--binary-only"], ""));
    assert!(output.contains("Already installed"));
}
