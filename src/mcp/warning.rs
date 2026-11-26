use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    Status,
    Enable,
    Disable,
}

#[derive(Serialize, JsonSchema)]
pub(super) struct Setting {
    pub warnings_enabled: bool,
}

#[derive(Serialize, JsonSchema)]
pub(super) struct Warning {
    pub accepted: bool,
    pub code: &'static str,
    pub risk: &'static str,
    pub message: &'static str,
}

pub(super) fn detect(command: &str) -> Option<&'static str> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut chars = command.chars().peekable();
    let mut quote = None;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if q == c => quote = None,
            (None, '\'' | '"') => quote = Some(c),
            (None, '\\')
                if chars
                    .peek()
                    .is_some_and(|c| c.is_whitespace() || matches!(c, '\'' | '"')) =>
            {
                if let Some(next) = chars.next().filter(|&c| c != '\n') {
                    word.push(next);
                }
            }
            (None, ';' | '|' | '&' | '\r' | '\n') => {
                finish(&mut words, &mut word);
                if let Some(risk) = classify(&words) {
                    return Some(risk);
                }
                words.clear();
            }
            (None, c) if c.is_whitespace() => finish(&mut words, &mut word),
            (_, c) => word.push(c),
        }
    }
    finish(&mut words, &mut word);
    classify(&words)
}

fn finish(words: &mut Vec<String>, word: &mut String) {
    if !word.is_empty() {
        words.push(std::mem::take(word).to_ascii_lowercase());
    }
}

fn classify(words: &[String]) -> Option<&'static str> {
    let start = words.iter().position(|word| {
        !matches!(
            word.as_str(),
            "sudo" | "command" | "exec" | "env" | "doas" | "(" | "{"
        ) && !word.contains('=')
    })?;
    let command = words[start]
        .trim_start_matches(['(', '{'])
        .rsplit(['/', '\\'])
        .next()?;
    let command = command.strip_suffix(".exe").unwrap_or(command);
    let args = &words[start + 1..];
    let has = |value: &str| args.iter().any(|arg| arg == value);
    let flag = |short: char| {
        args.iter()
            .take_while(|arg| arg.as_str() != "--")
            .any(|arg| {
                arg.strip_prefix('-')
                    .is_some_and(|flags| !flags.starts_with('-') && flags.contains(short))
            })
    };
    match command {
        "rm" if flag('r') || flag('R') || has("--recursive") || has("-recurse") => {
            Some("recursive file deletion")
        }
        "remove-item" | "ri" | "rmdir" | "rd" | "del" | "erase"
            if has("-recurse")
                || has("/s")
                || has("/q")
                || has("*")
                || (has("-force") && args.len() >= 2) =>
        {
            Some("bulk file deletion")
        }
        "format" | "diskpart" | "wipefs" | "fdisk" | "parted" | "mkfs" => {
            Some("disk formatting or partition modification")
        }
        name if name.starts_with("mkfs.") => Some("disk formatting"),
        "dd" if args
            .iter()
            .any(|arg| arg.starts_with("of=/dev/") || arg.starts_with("of=\\\\.\\")) =>
        {
            Some("direct device overwrite")
        }
        "shutdown" | "reboot" | "halt" | "poweroff" | "stop-computer" | "restart-computer" => {
            Some("host shutdown or restart")
        }
        "git" if has("reset") && has("--hard") => Some("Git working tree reset"),
        "git"
            if has("clean")
                && (flag('f') || has("--force"))
                && !(flag('n') || has("--dry-run")) =>
        {
            Some("deletion of untracked Git files")
        }
        "git"
            if has("push")
                && (flag('f')
                    || has("--force")
                    || args.iter().any(|arg| arg.starts_with("--force-with-lease"))) =>
        {
            Some("remote Git history replacement")
        }
        "dropdb" | "truncate" => Some("database removal or file truncation"),
        "psql" | "mysql" | "sqlite3" | "sqlcmd"
            if args.iter().any(|arg| {
                ["drop database", "drop table", "truncate table"]
                    .iter()
                    .any(|sql| arg.contains(sql))
            }) =>
        {
            Some("destructive SQL operation")
        }
        "docker" | "podman" if has("prune") || (has("down") && has("--volumes")) => {
            Some("removal of containers, images, or volumes")
        }
        "kubectl" if has("delete") && (has("--all") || has("namespace") || has("namespaces")) => {
            Some("bulk Kubernetes resource deletion")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advisory_matches_common_high_impact_commands() {
        for cmd in [
            "cd workspace && /bin/rm -rf build",
            "Remove-Item -Recurse 'folder with a space'",
            "cmd.exe /c echo test && rd /s build",
            "git push --force-with-lease origin main",
            "git clean -fd",
            "sqlite3 local.db 'DROP TABLE test;'",
            "sudo dd if=image of=/dev/sda",
        ] {
            assert!(detect(cmd).is_some(), "{cmd}");
        }
        for cmd in [
            "printf '%s\\n' 'rm -rf build'",
            "git clean -nfd",
            "git push",
            "npm run dev",
            "rm tmp.txt",
        ] {
            assert!(detect(cmd).is_none(), "{cmd}");
        }
    }
}
