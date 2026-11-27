use std::{path::Path, process::Stdio, time::Duration};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
};

pub struct Mcp {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
    next: u64,
}

impl Mcp {
    pub async fn start(args: &[&str]) -> Self {
        Self::start_at(Path::new(env!("CARGO_BIN_EXE_continuum")), args).await
    }

    pub async fn start_at(executable: &Path, args: &[&str]) -> Self {
        let mut child = Command::new(executable)
            .arg("serve")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut client = Self {
            child,
            input,
            output,
            next: 1,
        };
        let result = client.request("initialize", json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"continuum-test","version":"1"}})).await;
        assert_eq!(result["protocolVersion"], "2025-11-25", "{result}");
        assert!(result["capabilities"].get("tools").is_some(), "{result}");
        client
            .send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
        client
    }

    pub async fn send(&mut self, value: Value) {
        self.input
            .write_all(format!("{value}\n").as_bytes())
            .await
            .unwrap();
    }

    pub async fn begin(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await;
        id
    }

    pub async fn response(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(12), self.output.next_line())
            .await
            .expect("MCP response timed out")
            .unwrap()
            .expect("MCP output ended early");
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("non-protocol stdout {line:?}: {error}"))
    }

    pub async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.begin(method, params).await;
        loop {
            let response = self.response().await;
            if response["id"] == id {
                assert!(response.get("error").is_none(), "{response}");
                return response["result"].clone();
            }
        }
    }

    pub async fn tool(&mut self, name: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name":name,"arguments":args}))
            .await
    }

    pub async fn ok(&mut self, name: &str, args: Value) -> Value {
        let result = self.tool(name, args).await;
        assert_ne!(result["isError"], true, "{name}: {result}");
        result["structuredContent"].clone()
    }

    pub async fn create(&mut self, args: Value) -> String {
        let mut result = self.ok("terminal_create", args).await;
        let id = result["id"].as_str().unwrap().to_string();
        let mut cursor = result["output_cursor"].clone();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
        while result["state"] == "starting" && tokio::time::Instant::now() < deadline {
            result = self
                .ok(
                    "terminal_check",
                    json!({"id":id,"cursor":cursor,"wait_ms":250}),
                )
                .await;
            cursor = result["next_cursor"].clone();
        }
        assert_eq!(result["state"], "active", "{result}");
        id
    }

    pub async fn command(&mut self, id: &str, command: &str) -> Value {
        let result = self
            .ok(
                "terminal_execute",
                json!({"id":id,"command":command,"wait_ms":3000}),
            )
            .await;
        self.wait_for_completion(id, result).await
    }

    pub async fn wait_for_completion(&mut self, id: &str, mut result: Value) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
        while matches!(
            result["command_state"].as_str(),
            Some("submitted" | "running")
        ) && tokio::time::Instant::now() < deadline
        {
            let snapshot = self
                .ok(
                    "terminal_check",
                    json!({"id":id,"cursor":result["next_cursor"],"wait_ms":250}),
                )
                .await;
            let output = [
                result["output"].as_str().unwrap(),
                snapshot["output"].as_str().unwrap(),
            ]
            .concat();
            result
                .as_object_mut()
                .unwrap()
                .extend(snapshot.as_object().unwrap().clone());
            result["output"] = Value::String(output);
        }
        if cfg!(windows)
            && matches!(
                result["command_state"].as_str(),
                Some("submitted" | "running")
            )
        {
            let raw = self
                .ok(
                    "terminal_check",
                    json!({"id":id,"mode":"tail","format":"raw","max_bytes":1024}),
                )
                .await;
            result["raw_tail_base64"] = raw["output"].clone();
        }
        result
    }

    pub async fn finish(mut self) {
        drop(self.input);
        let status = tokio::time::timeout(Duration::from_secs(8), self.child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(status.success(), "{status}");
    }
}

pub fn shell() -> &'static str {
    if cfg!(windows) {
        // Match the server's auto selection while the dedicated ConPTY test
        // continues to exercise Windows PowerShell.
        if which::which("pwsh").is_ok() {
            "pwsh"
        } else {
            "powershell"
        }
    } else {
        "bash"
    }
}

pub fn select<'a>(unix: &'a str, windows: &'a str) -> &'a str {
    if cfg!(windows) { windows } else { unix }
}
