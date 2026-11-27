mod common;

use std::{fs, time::Duration};

use common::{Mcp, select, shell};
use serde_json::{Value, json};

#[tokio::test]
async fn discover_persist_and_close() {
    let project = tempfile::tempdir().unwrap();
    fs::create_dir(project.path().join("space dir")).unwrap();
    let mut client = Mcp::start(&[]).await;
    let list = client.request("tools/list", json!({})).await;
    let mut names: Vec<_> = list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| {
            assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
            assert!(tool["outputSchema"].is_object(), "{tool}");
            assert_eq!(
                tool["annotations"]["readOnlyHint"] == true,
                tool["name"] == "terminal_check",
                "{tool}"
            );
            tool["name"].as_str().unwrap()
        })
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "terminal_check",
            "terminal_close",
            "terminal_create",
            "terminal_execute"
        ]
    );
    let id = client
        .create(json!({"shell":shell(),"cwd":project.path(),"name":"persist"}))
        .await;
    let start = client
        .ok("terminal_check", json!({"id":id,"mode":"tail"}))
        .await;
    let definition = select(
        "cd 'space dir'; export VALUE='hello there'; local_value=58; f() {\nprintf 'RESULT:%s:%s:%s:%s\\n' \"$PWD\" \"$VALUE\" \"$local_value\" \"$$\";\n}",
        "Set-Location 'space dir'; $env:VALUE = 'hello there'; $local_value = 58; function f {\n[Console]::WriteLine(\"RESULT:$pwd|$env:VALUE|$local_value|$PID\")\n}",
    );
    let first = client.command(&id, definition).await;
    assert_eq!(first["accepted"], true, "{first}");
    assert_eq!(first["command_state"], "completed", "{first}");
    let second = client.command(&id, "f").await;
    let observed = second["output"].as_str().unwrap();
    assert!(
        observed.lines().any(|line| line.contains("RESULT:")
            && line.contains("space dir")
            && line.contains("hello there")
            && line.contains("58")),
        "{second}"
    );
    let third = client.command(&id, "f").await;
    let result = |value: &Value| {
        value["output"]
            .as_str()
            .unwrap()
            .lines()
            .find(|line| line.starts_with("RESULT:"))
            .map(str::to_owned)
    };
    if let Some(result) = result(&second) {
        assert!(
            third["output"].as_str().unwrap().contains(&result),
            "{third}"
        );
    }
    if cfg!(unix) {
        let result = client.command(&id, "false").await;
        assert_eq!(result["exit_code"], 1, "{result}");
        let result = client.command(&id, "printf 'PREV:%s\\n' \"$?\"").await;
        assert!(
            result["output"].as_str().unwrap().contains("PREV:1"),
            "{result}"
        );
    }
    let a = client
        .ok(
            "terminal_check",
            json!({"id":id,"cursor":start["next_cursor"],"format":"plain"}),
        )
        .await;
    let page_bytes = cursor(&a["next_cursor"]) - cursor(&start["next_cursor"]);
    let b = client
        .ok(
            "terminal_check",
            json!({"id":id,"cursor":start["next_cursor"],"format":"plain","max_bytes":page_bytes}),
        )
        .await;
    assert_eq!(a["output"], b["output"]);
    assert!(a["next_cursor"].as_str().unwrap().parse::<u64>().unwrap() > 0);
    let list = client.ok("terminal_check", json!({})).await;
    assert_eq!(list["sessions"][0]["id"], id);
    let closed = client.ok("terminal_close", json!({"id":id})).await;
    assert_eq!(closed["shell_reaped"], true, "{closed}");
    assert_eq!(
        client.ok("terminal_close", json!({"id":id})).await["already_closed"],
        true
    );
    client.finish().await;
}

#[tokio::test]
async fn warning_holds_write_until_confirmed_and_toggle_is_scoped() {
    let temp = tempfile::tempdir().unwrap();
    for name in ["fixture-a", "fixture-b", "fixture-c"] {
        fs::create_dir(temp.path().join(name)).unwrap();
        fs::write(temp.path().join(name).join("scratch"), "fixture").unwrap();
    }
    let mut client = Mcp::start(&[]).await;
    let id = client
        .create(json!({"cwd":temp.path(),"shell":shell()}))
        .await;
    let remove = select("rm -rf --", "Remove-Item -Recurse -Force");
    let command = format!("{remove} fixture-a");
    let warning = client
        .ok("terminal_execute", json!({"id":id,"command":command}))
        .await;
    assert_eq!(warning["accepted"], false);
    assert_eq!(warning["code"], "dangerous_command");
    assert!(temp.path().join("fixture-a/scratch").exists());
    assert_eq!(
        client.ok("terminal_check", json!({"id":id})).await["command_state"],
        "idle"
    );
    let output = client
        .ok(
            "terminal_execute",
            json!({"id":id,"command":command,"confirm_dangerous":true,"wait_ms":3000}),
        )
        .await;
    let output = client.wait_for_completion(&id, output).await;
    assert_eq!(output["command_state"], "completed", "{output}");
    assert!(!temp.path().join("fixture-a").exists(), "{output}");
    let invalid = client
        .tool("terminal_execute", json!({"warning_action":"disable"}))
        .await;
    assert_eq!(invalid["isError"], true);
    assert_eq!(
        client
            .ok("terminal_execute", json!({"warning_action":"status"}))
            .await["warnings_enabled"],
        true
    );
    assert_eq!(
        client
            .ok(
                "terminal_execute",
                json!({"warning_action":"disable","confirm_warning_change":true})
            )
            .await["warnings_enabled"],
        false
    );
    let output = client.command(&id, &format!("{remove} fixture-b")).await;
    assert_eq!(output["command_state"], "completed", "{output}");
    assert!(!temp.path().join("fixture-b").exists(), "{output}");
    assert_eq!(
        client
            .ok("terminal_execute", json!({"warning_action":"enable"}))
            .await["warnings_enabled"],
        true
    );
    assert_eq!(
        client.command(&id, &format!("{remove} fixture-c")).await["accepted"],
        false
    );
    assert!(temp.path().join("fixture-c/scratch").exists());
    client.finish().await;
    let mut second = Mcp::start(&[]).await;
    assert_eq!(
        second
            .ok("terminal_execute", json!({"warning_action":"status"}))
            .await["warnings_enabled"],
        true
    );
    second.finish().await;
}

#[tokio::test]
async fn foreground_literal_input_and_oversize_validation() {
    let mut client = Mcp::start(&["--input-bytes", "1024", "--wait-ms", "4000"]).await;
    let id = client.create(json!({"shell":shell()})).await;
    let work = select(
        "printf 'INTERACTIVE_READY\\n'; read -r answer; printf 'ANSWER:%s\\n' \"$answer\"",
        "[Console]::WriteLine('INTERACTIVE_READY'); $answer = [Console]::ReadLine(); [Console]::WriteLine(\"ANSWER:$answer\")",
    );
    let result = client
        .ok(
            "terminal_execute",
            json!({"id":id,"command":work,"wait_ms":0}),
        )
        .await;
    assert!(
        matches!(
            result["command_state"].as_str(),
            Some("submitted" | "running")
        ),
        "{result}"
    );
    let busy = client
        .tool(
            "terminal_execute",
            json!({"id":id,"command":"echo should-not-run","assume_shell_ready":true}),
        )
        .await;
    assert_eq!(busy["structuredContent"]["code"], "busy", "{busy}");
    wait_for(&mut client, &id, "INTERACTIVE_READY").await;
    let input = client
        .ok(
            "terminal_execute",
            json!({"id":id,"mode":"input","command":"hello"}),
        )
        .await;
    assert_eq!(input["accepted"], true);
    let enter = client
        .ok(
            "terminal_execute",
            json!({"id":id,"mode":"control","key":"ENTER","wait_ms":3000}),
        )
        .await;
    assert_eq!(enter["accepted"], true);
    wait_for(&mut client, &id, "ANSWER:hello").await;
    for args in [
        json!({"id":id,"command":"x".repeat(1025)}),
        json!({"id":id,"mode":"invalid","command":"echo invalid"}),
        json!({"id":id,"mode":"control","key":"CTRL_D","wait_ms":4001}),
        json!({"id":"invalid","command":"echo invalid"}),
    ] {
        assert_eq!(client.tool("terminal_execute", args).await["isError"], true);
    }
    client.finish().await;
}

async fn wait_for(client: &mut Mcp, id: &str, expected: &str) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut cursor = json!("0");
    let mut output = String::new();
    loop {
        let range = client
            .ok(
                "terminal_check",
                json!({"id":id,"cursor":cursor,"format":"plain","wait_ms":250}),
            )
            .await;
        output.push_str(range["output"].as_str().unwrap());
        if output.lines().any(|line| line.trim() == expected) {
            return output;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "expected {expected:?}; observed {output:?}"
        );
        cursor = range["next_cursor"].clone();
    }
}

#[tokio::test]
async fn available_secondary_shells_and_large_unicode_command() {
    let mut client = Mcp::start(&[]).await;
    let candidates = if cfg!(windows) {
        &["cmd", "pwsh"][..]
    } else {
        &["sh", "zsh", "pwsh"][..]
    };
    for candidate in candidates {
        if which::which(candidate).is_err() {
            continue;
        }
        let id = client.create(json!({"shell":candidate})).await;
        let output = client.command(&id, "echo SECONDARY_SHELL_OK").await;
        assert_eq!(
            output["command_state"], "completed",
            "{candidate}: {output}"
        );
        assert!(
            output["output"]
                .as_str()
                .unwrap()
                .lines()
                .any(|line| line.trim() == "SECONDARY_SHELL_OK"),
            "{candidate}: {output}"
        );
        client
            .ok("terminal_close", json!({"id":id,"force":true}))
            .await;
    }
    let id = client.create(json!({"shell":shell()})).await;
    let command = format!(
        "# {}\n{}",
        "content with spaces ".repeat(300),
        select(
            "printf '%s\\n' 'UNICODE: español and 世界'",
            "[Console]::WriteLine('UNICODE: español and 世界')"
        )
    );
    let response = client
        .ok(
            "terminal_execute",
            json!({"id":id,"command":command,"wait_ms":5000,"max_bytes":65536}),
        )
        .await;
    let response = client.wait_for_completion(&id, response).await;
    assert_eq!(response["command_state"], "completed", "{response}");
    wait_for(&mut client, &id, "UNICODE: español and 世界").await;
    client.finish().await;
}

#[cfg(windows)]
#[tokio::test]
async fn conpty_tracks_wrapped_markers_after_screen_scrolling() {
    let mut client = Mcp::start(&[]).await;
    for cols in [10, 64, 80, 120] {
        let id = client
            .create(json!({"shell":"powershell","cols":cols}))
            .await;
        let output = client
            .command(
                &id,
                "1..80 | ForEach-Object { [Console]::WriteLine('row for scrolling') }",
            )
            .await;
        assert_eq!(
            output["command_state"], "completed",
            "cols {cols}: {output}"
        );
        let silent = client
            .command(&id, "$env:CONTINUUM_WRAP_TEST = 'set'")
            .await;
        assert_eq!(
            silent["command_state"], "completed",
            "cols {cols}: {silent}"
        );
        let recovered = client
            .command(&id, "[Console]::WriteLine($env:CONTINUUM_WRAP_TEST)")
            .await;
        assert_eq!(
            recovered["command_state"], "completed",
            "cols {cols}: {recovered}"
        );
        assert!(
            recovered["output"]
                .as_str()
                .unwrap()
                .lines()
                .any(|line| line.trim() == "set"),
            "cols {cols}: {recovered}"
        );
        client
            .ok("terminal_close", json!({"id":id,"force":true}))
            .await;
    }
    client.finish().await;
}

#[cfg(unix)]
#[tokio::test]
async fn interrupt_foreground_and_recover_shell() {
    let mut client = Mcp::start(&[]).await;
    let id = client.create(json!({"shell":"bash"})).await;
    client
        .ok(
            "terminal_execute",
            json!({"id":id,"command":"sh -c 'printf \"FOREGROUND_READY\\n\"; exec sleep 30'"}),
        )
        .await;
    wait_for(&mut client, &id, "FOREGROUND_READY").await;
    let interrupted = client
        .ok(
            "terminal_execute",
            json!({"id":id,"mode":"control","key":"CTRL_C","wait_ms":1000}),
        )
        .await;
    assert_eq!(interrupted["accepted"], true, "{interrupted}");
    // Literal input deliberately has no automatic shell-readiness assumption.
    client.ok("terminal_execute", json!({"id":id,"mode":"input","command":"echo SHELL_READY_AFTER_INTERRUPT","append_newline":true})).await;
    wait_for(&mut client, &id, "SHELL_READY_AFTER_INTERRUPT").await;
    let command = client
        .ok(
            "terminal_execute",
            json!({"id":id,"command":"echo CONTINUED","assume_shell_ready":true,"wait_ms":2000}),
        )
        .await;
    assert_eq!(command["command_state"], "completed", "{command}");
    client.finish().await;
}

#[tokio::test]
async fn compact_pages_share_plain_cursor_and_keep_unique_diagnostics() {
    let mut client = Mcp::start(&[]).await;
    let id = client.create(json!({"shell":shell()})).await;
    let before = client
        .ok("terminal_check", json!({"id":id,"mode":"tail"}))
        .await;
    let command = select(
        "i=0; while [ \"$i\" -lt 120 ]; do printf 'warning: same redundant dependency warning\\n'; i=$((i+1)); done; printf 'ERROR: unique diagnostic\\n'",
        "1..120 | ForEach-Object { [Console]::WriteLine('warning: same redundant dependency warning') }; [Console]::WriteLine('ERROR: unique diagnostic')",
    );
    let result = client.command(&id, command).await;
    assert_eq!(result["command_state"], "completed", "{result}");
    let plain = client
        .ok(
            "terminal_check",
            json!({"id":id,"cursor":before["next_cursor"],"format":"plain"}),
        )
        .await;
    // The shell may print its next prompt between reads. Compare the same byte range.
    let page_bytes = cursor(&plain["next_cursor"]) - cursor(&before["next_cursor"]);
    let compact = client
        .ok(
            "terminal_check",
            json!({"id":id,"cursor":before["next_cursor"],"format":"compact","max_bytes":page_bytes}),
        )
        .await;
    assert_eq!(plain["next_cursor"], compact["next_cursor"]);
    let compact_text = compact["output"].as_str().unwrap();
    assert!(
        compact_text.contains("ERROR: unique diagnostic"),
        "{compact_text}"
    );
    assert!(
        compact_text.contains("previous line repeated"),
        "{compact_text}"
    );
    assert!(compact["compaction"]["bytes_saved"].as_u64().unwrap() > 4_000);
    assert!(
        plain["output"]
            .as_str()
            .unwrap()
            .matches("warning: same redundant dependency warning")
            .count()
            >= 120
    );
    let raw = client
        .ok(
            "terminal_check",
            json!({"id":id,"mode":"tail","format":"raw"}),
        )
        .await;
    assert_eq!(raw["encoding"], "base64");
    let screen = client
        .ok("terminal_check", json!({"id":id,"mode":"screen"}))
        .await;
    assert_eq!(screen["alternate_screen"], false);
    client.finish().await;
}

fn cursor(value: &Value) -> u64 {
    value.as_str().unwrap().parse().unwrap()
}

#[tokio::test]
async fn concurrent_long_poll_cancel_and_close() {
    let mut client = Mcp::start(&["--max-sessions", "1"]).await;
    let id = client.create(json!({"shell":shell()})).await;
    let exceeded = client.tool("terminal_create", json!({})).await;
    assert_eq!(
        exceeded["structuredContent"]["code"], "capacity",
        "{exceeded}"
    );
    let cursor = client
        .ok("terminal_check", json!({"id":id,"mode":"tail"}))
        .await["next_cursor"]
        .clone();
    let request = client
        .begin(
            "tools/call",
            json!({"name":"terminal_check","arguments":{"id":id,"cursor":cursor,"wait_ms":30000}}),
        )
        .await;
    client.send(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":request,"reason":"test cancellation"}})).await;
    let wait = client
        .begin(
            "tools/call",
            json!({"name":"terminal_check","arguments":{"id":id,"cursor":cursor,"wait_ms":30000}}),
        )
        .await;
    let close = client
        .ok("terminal_close", json!({"id":id,"force":true}))
        .await;
    assert_eq!(close["shell_reaped"], true, "{close}");
    assert_ne!(request, wait);
    let second = client.create(json!({"shell":shell()})).await;
    let output = client
        .ok(
            "terminal_execute",
            json!({"id":second,"command":select("exit 7", "exit 7"),"wait_ms":3000}),
        )
        .await;
    let snapshot = if output["state"] == "closed" {
        output
    } else {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let snapshot = client
                .ok(
                    "terminal_check",
                    json!({"id":second,"cursor":output["next_cursor"],"wait_ms":200}),
                )
                .await;
            if snapshot["state"] == "closed" {
                break snapshot;
            }
            assert!(tokio::time::Instant::now() < deadline, "{snapshot}");
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    };
    assert_eq!(snapshot["shell_exit_code"], 7, "{snapshot}");
    client.finish().await;
}
