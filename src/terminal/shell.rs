use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use portable_pty::CommandBuilder;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Error, command::Marker};

/// Supported interactive shell dialects. Availability is checked on the host.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Shell {
    #[default]
    Auto,
    Bash,
    Zsh,
    Sh,
    Powershell,
    Pwsh,
    Cmd,
}

impl Shell {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Sh => "sh",
            Self::Powershell => "powershell",
            Self::Pwsh => "pwsh",
            Self::Cmd => "cmd",
        }
    }

    pub(crate) fn supported() -> &'static [Self] {
        if cfg!(windows) {
            &[Self::Pwsh, Self::Powershell, Self::Cmd]
        } else {
            &[Self::Bash, Self::Zsh, Self::Sh, Self::Pwsh]
        }
    }

    fn locate(self) -> Option<PathBuf> {
        locate_shell(self.name(), &std::env::var_os("PATH")?)
    }

    pub(crate) fn available() -> Vec<Self> {
        Self::supported()
            .iter()
            .copied()
            .filter(|shell| shell.locate().is_some())
            .collect()
    }

    pub(crate) fn resolve(self) -> Result<(Self, PathBuf), Error> {
        let known = Self::supported();
        if self != Self::Auto {
            return known
                .contains(&self)
                .then(|| self.locate())
                .flatten()
                .map(|path| (self, path))
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "shell '{}' is unavailable on this platform",
                        self.name()
                    ))
                });
        }
        #[cfg(unix)]
        if let Some(preferred) = std::env::var_os("SHELL").map(PathBuf::from)
            && preferred.is_absolute()
            && preferred.is_file()
            && let Some(shell) = known.iter().copied().find(|candidate| {
                preferred
                    .file_name()
                    .is_some_and(|name| name == candidate.name())
            })
        {
            return Ok((shell, preferred));
        }
        known
            .iter()
            .find_map(|&shell| shell.locate().map(|path| (shell, path)))
            .ok_or_else(|| {
                Error::Backend("no supported interactive shell was found on PATH".into())
            })
    }

    pub(super) fn powershell(self) -> bool {
        matches!(self, Self::Pwsh | Self::Powershell)
    }

    pub(super) fn builder(
        self,
        path: &Path,
        cwd: &Path,
        env: BTreeMap<String, String>,
        marker: &Marker,
    ) -> CommandBuilder {
        let mut command = CommandBuilder::new(path.as_os_str());
        command.cwd(cwd.as_os_str());
        command.env_clear();
        for key in [
            "PATH",
            "HOME",
            "USER",
            "LOGNAME",
            "LANG",
            "LC_ALL",
            "LC_CTYPE",
            "TMPDIR",
            "TEMP",
            "TMP",
            "USERPROFILE",
            "USERNAME",
            "SystemRoot",
            "SystemDrive",
            "ComSpec",
            "PATHEXT",
            "APPDATA",
            "LOCALAPPDATA",
            "ProgramData",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "HOMEDRIVE",
            "HOMEPATH",
            "WINDIR",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command.env("TERM", "xterm-256color");
        for (key, value) in env {
            command.env(key, value);
        }
        match self {
            Self::Bash => command.args(["--noprofile", "--norc", "-i"]),
            Self::Zsh => command.args(["-f", "-i"]),
            Self::Sh => command.arg("-i"),
            Self::Powershell | Self::Pwsh => {
                let mut startup = "Remove-Module PSReadLine -ErrorAction SilentlyContinue; [Console]::InputEncoding = [Text.UTF8Encoding]::new($false); [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); $OutputEncoding = [Console]::OutputEncoding".to_owned();
                if cfg!(unix) {
                    // The Unix ConsoleHost can consume input while initializing its readline loop.
                    use std::fmt::Write as _;
                    let _ = write!(
                        startup,
                        "; [Console]::WriteLine(('[[continuum:'+'{}:ready]]'))",
                        marker.nonce
                    );
                }
                command.args(["-NoLogo", "-NoProfile", "-NoExit", "-Command", &startup]);
            }
            Self::Cmd => {
                command.args(["/D", "/Q"]);
                command.env("PROMPT", marker.cmd_prompt());
            }
            Self::Auto => unreachable!("auto is resolved before startup"),
        }
        if !self.powershell() && self != Self::Cmd {
            command.env("HISTFILE", "/dev/null");
            command.env_remove("ENV");
            command.env_remove("BASH_ENV");
        }
        command
    }

    pub(super) fn bootstrap(self, marker: &Marker) -> Option<Vec<u8>> {
        if self == Self::Cmd || (cfg!(unix) && self.powershell()) {
            return None;
        }
        let body = if self.powershell() {
            format!(
                "[Console]::Write(('[[continuum:'+'{}:ready]]'))",
                marker.nonce
            )
        } else {
            format!(
                "command printf '%s%s' '[[continuum:' '{}:ready]]'",
                marker.nonce
            )
        };
        let mut bytes = body.into_bytes();
        bytes.push(b'\r');
        Some(bytes)
    }

    pub(super) fn encode(self, command: &str, id: Uuid, marker: &Marker) -> Result<Vec<u8>, Error> {
        let command = command.replace("\r\n", "\n").replace('\r', "\n");
        if command
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err(Error::Invalid(
                "command contains unsupported control characters; use input mode for literal input"
                    .into(),
            ));
        }
        if self == Self::Cmd {
            if command.contains('\n') || command.len() > 4096 {
                return Err(Error::Invalid(
                    "cmd command mode accepts a single line up to 4096 bytes".into(),
                ));
            }
            // cmd's cooked input recognizes CR as Enter.
            return Ok([command.as_bytes(), b"\r"].concat());
        }
        if self.powershell() {
            return Ok(encode_powershell(&command, id, marker).into_bytes());
        }
        Ok(encode_posix(&command, id, marker).into_bytes())
    }
}

fn locate_shell(name: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    let paths =
        std::env::join_paths(std::env::split_paths(path).filter(|p| p.is_absolute())).ok()?;
    if paths.is_empty() {
        return None;
    }
    which::which_in_global(name, Some(paths))
        .ok()?
        .find(|path| {
            path.is_absolute()
                // Windows starts a native executable, even if a batch alias occurs first.
                && (!cfg!(windows)
                    || path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
        })
}

fn encode_posix(command: &str, id: Uuid, marker: &Marker) -> String {
    use std::fmt::Write as _;
    let nonce = &marker.nonce;
    let variable = format!("__continuum_{nonce}");
    // Quote literal chunks, using octal for characters the line discipline or
    // interactive history expansion can rewrite. Each physical line is short.
    let mut script = format!(
        "eval \"$(command printf '%s%s\\n' '[[continuum:' '{nonce}:start:{id}]]' >/dev/tty; command printf '%s\\n' '(exit \"\u{24}{{{variable}:-0}}\")'; command printf '%b' \\"
    );
    for chunk in command.as_bytes().chunks(128) {
        script.push_str("\r'");
        for &byte in chunk {
            match byte {
                b' '..=b'~' if !matches!(byte, b'\'' | b'\\' | b'!') => {
                    script.push(char::from(byte))
                }
                _ => {
                    let _ = write!(script, "\\0{byte:03o}");
                }
            }
        }
        script.push_str("' \\");
    }
    let _ = write!(
        script,
        "\r'')\"; {variable}=$?; command printf '%s%s%s]]' '[[continuum:' '{nonce}:done:{id}:' \"\u{24}{variable}\"; (exit \"\u{24}{variable}\")\r"
    );
    script
}

fn encode_powershell(command: &str, id: Uuid, marker: &Marker) -> String {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::fmt::Write as _;
    let nonce = &marker.nonce;
    let encoded = STANDARD.encode(command);
    let start = format!("[Console]::Write(('[[continuum:'+'{nonce}:start:{id}]]'));");
    // Start the completion record on a fresh line, even when the command
    // leaves the cursor at the right margin.
    let done = format!(
        "[Console]::WriteLine(); [Console]::WriteLine(('[[continuum:'+'{nonce}:done:{id}:?]]'))"
    );
    if encoded.len() <= 512 {
        return format!(
            "{start} try {{ . ([scriptblock]::Create([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{encoded}')))) }} finally {{ {done} }}\r"
        );
    }
    // The legacy Windows ConsoleHost waits for a blank line after multiline
    // input, which can leak a newline into a foreground process on other
    // hosts. Send bounded standalone assignments before the execution line.
    let variable = format!("__continuum_{nonce}");
    let mut script = format!("\u{24}{variable} = [Text.StringBuilder]::new()\r");
    for chunk in encoded.as_bytes().chunks(512) {
        if let Ok(chunk) = std::str::from_utf8(chunk) {
            let _ = write!(script, "[void]\u{24}{variable}.Append('{chunk}')\r");
        }
    }
    let length = encoded.len();
    let _ = write!(
        script,
        "{start} try {{ if (\u{24}{variable}.Length -ne {length}) {{ throw 'Continuum input was incomplete' }}; . ([scriptblock]::Create([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String(\u{24}{variable}.ToString())))) }} finally {{ Remove-Variable '{variable}' -ErrorAction SilentlyContinue; {done} }}\r"
    );
    script
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_discovery_uses_only_absolute_path_entries() {
        let binary = std::env::current_exe().unwrap();
        let name = binary.file_name().unwrap().to_str().unwrap();
        let relative = std::env::join_paths([Path::new("."), Path::new("bin")]).unwrap();
        assert_eq!(locate_shell(name, &relative), None);
        let mixed = std::env::join_paths([Path::new("."), binary.parent().unwrap()]).unwrap();
        assert_eq!(locate_shell(name, &mixed), Some(binary));
    }
}
