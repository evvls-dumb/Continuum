//! Command-line entry point for the Continuum executable.

use std::{path::Path, process::Stdio, time::Duration};

use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::{
    mcp, setup,
    terminal::{Settings, Shell},
};

#[derive(Parser)]
#[command(
    name = "continuum",
    version,
    about = "Persistent terminals for AI agents"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the local MCP server over stdio.
    Serve(Settings),
    /// Register Continuum with coding agents and install supported workflow skills.
    Setup(setup::Options),
    /// Remove settings and skill files owned by a previous setup.
    Uninstall(setup::Options),
    /// Inspect PTY availability, MCP protocol and agent installation.
    Doctor,
}

/// Parse the CLI and perform the requested command.
pub fn run() -> Result<(), String> {
    let command = Cli::parse().command;
    match command {
        Command::Setup(options) => setup::change(options, false),
        Command::Uninstall(options) => setup::change(options, true),
        Command::Doctor => runtime(doctor()),
        Command::Serve(settings) => {
            let subscriber = tracing_subscriber::fmt()
                .with_writer(std::io::stderr)
                .with_ansi(false)
                .with_max_level(tracing::Level::WARN)
                .finish();
            let _ = tracing::subscriber::set_global_default(subscriber);
            runtime(mcp::serve(settings))
        }
    }
}

fn runtime(future: impl Future<Output = Result<(), String>>) -> Result<(), String> {
    crate::terminal::configure_platform()
        .map_err(|error| format!("PTY platform initialization failed: {error}"))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| format!("could not start the async runtime: {error}"))?;
    let result = runtime.block_on(future);
    runtime.shutdown_timeout(Duration::from_millis(300));
    result
}

async fn doctor() -> Result<(), String> {
    println!(
        "Continuum {} · {} {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let size = portable_pty::PtySize {
        rows: 24,
        cols: 80,
        pixel_width: 0,
        pixel_height: 0,
    };
    let pty = portable_pty::native_pty_system().openpty(size).map_err(
        |_| "could not open a platform pseudoterminal; check the OS version and terminal access",
    )?;
    drop(pty);
    println!("Platform pseudoterminal opened");
    let installed = Shell::available();
    if installed.is_empty() {
        return Err("no supported shell was found on PATH".into());
    }
    println!(
        "Shells detected · {}",
        installed
            .iter()
            .map(|shell| shell.name())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let executable = std::env::current_exe()
        .map_err(|error| format!("could not resolve executable: {error}"))?;
    tokio::time::timeout(Duration::from_secs(5), probe(&executable))
        .await
        .map_err(|_| "MCP self-check timed out")??;
    println!("MCP handshake and four-tool discovery passed");
    setup::diagnose()
}

async fn probe(executable: &Path) -> Result<(), String> {
    let mut child = tokio::process::Command::new(executable)
        .arg("serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("could not launch MCP self-check: {error}"))?;
    let mut input = child.stdin.take().ok_or("self-check stdin unavailable")?;
    let mut output =
        BufReader::new(child.stdout.take().ok_or("self-check stdout unavailable")?).lines();
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"continuum-doctor","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    ];
    for request in requests {
        input
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(|error| error.to_string())?;
        if request.get("id").is_none() {
            continue;
        }
        let response = output
            .next_line()
            .await
            .map_err(|error| error.to_string())?
            .ok_or("MCP self-check reached unexpected EOF")?;
        let response: Value =
            serde_json::from_str(&response).map_err(|_| "invalid MCP self-check response")?;
        if response.get("id") != request.get("id") || response.get("result").is_none() {
            return Err("MCP self-check did not receive the expected response".into());
        }
        if request["id"] == 2 {
            let mut names: Vec<_> = response["result"]["tools"]
                .as_array()
                .ok_or("MCP self-check received no tool list")?
                .iter()
                .filter_map(|tool| tool["name"].as_str())
                .collect();
            names.sort_unstable();
            if names
                != [
                    "terminal_check",
                    "terminal_close",
                    "terminal_create",
                    "terminal_execute",
                ]
            {
                return Err("MCP self-check received an unexpected tool list".into());
            }
        }
    }
    drop(input);
    if !child
        .wait()
        .await
        .map_err(|error| error.to_string())?
        .success()
    {
        return Err("MCP self-check process returned an error".into());
    }
    Ok(())
}
