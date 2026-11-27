//! Interactive installer for Continuum release bundles.

mod payload;

use std::{
    io::{self, BufRead, Write},
    path::PathBuf,
    process::ExitCode,
};

use clap::Parser;
use continuum_mcp::setup::{Agent, detect_user_clients, register_user_clients};

const BANNER: [&str; 5] = [
    r"   ____ ___  _   _ _____ ___ _   _ _   _ _   _ __  __",
    r"  / ___/ _ \| \ | |_   _|_ _| \ | | | | | | | |  \/  |",
    r" | |  | | | |  \| | | |  | ||  \| | | | | | | | |\/| |",
    r" | |__| |_| | |\  | | |  | || |\  | |_| | |_| | |  | |",
    r"  \____\___/|_| \_| |_| |___|_| \_|\___/ \___/|_|  |_|",
];

#[derive(Parser)]
#[command(
    name = "continuum-install",
    version,
    about = "Install Continuum and connect your coding agents"
)]
struct Options {
    /// Use this server binary instead of the one next to the installer.
    #[arg(long, value_name = "FILE")]
    source: Option<PathBuf>,
    /// Install into this directory instead of your platform's default.
    #[arg(long, value_name = "DIR")]
    bin_dir: Option<PathBuf>,
    /// Register this client in user scope. Repeat to select multiple clients.
    #[arg(long, value_enum, conflicts_with_all = ["all", "binary_only"])]
    agent: Vec<Agent>,
    /// Register all detected clients without prompting.
    #[arg(long, conflicts_with = "binary_only")]
    all: bool,
    /// Install only the executable without prompting.
    #[arg(long)]
    binary_only: bool,
    /// Replace a different Continuum binary at the destination.
    #[arg(long)]
    replace: bool,
}

fn main() -> ExitCode {
    if let Err(error) = run(Options::parse()) {
        eprintln!("continuum-install: {error}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn run(options: Options) -> Result<(), String> {
    let bin_dir = options.bin_dir.map_or_else(payload::default_bin_dir, Ok)?;
    let source = options.source.map_or_else(payload::bundled_binary, Ok)?;
    let destination = std::path::absolute(bin_dir)
        .map_err(|error| format!("could not resolve installation directory: {error}"))?
        .join(payload::EXECUTABLE);

    let selected = {
        let mut output = anstream::stdout();
        banner(&mut output, &destination).map_err(|error| error.to_string())?;
        if options.binary_only {
            Vec::new()
        } else if !options.agent.is_empty() {
            options.agent
        } else {
            let detected = detect_user_clients()?;
            if options.all {
                detected
            } else {
                let Some(selected) =
                    choose_clients(&mut io::stdin().lock(), &mut output, &detected)
                        .map_err(|error| error.to_string())?
                else {
                    println!("Installation cancelled.");
                    return Ok(());
                };
                selected
            }
        }
    };

    let result = payload::install(&source, &destination, options.replace)?;
    println!("{} {:?}", result, destination);
    if selected.is_empty() {
        println!(
            "To register a client later, run the installed executable with `setup --agent <name>`."
        );
    } else {
        register_user_clients(&destination, &selected).map_err(|error| {
            format!("binary available at {destination:?}; client setup failed: {error}")
        })?;
    }
    Ok(())
}

fn banner(output: &mut impl Write, destination: &std::path::Path) -> io::Result<()> {
    writeln!(output)?;
    for (line, color) in BANNER.iter().zip([96, 96, 94, 94, 95]) {
        writeln!(output, "\x1b[1;{color}m{line}\x1b[0m")?;
    }
    writeln!(
        output,
        "\n  Continuum installer {}",
        env!("CARGO_PKG_VERSION")
    )?;
    writeln!(output, "  Install to {destination:?}\n")
}

fn choose_clients(
    input: &mut impl BufRead,
    output: &mut impl Write,
    detected: &[Agent],
) -> io::Result<Option<Vec<Agent>>> {
    writeln!(output, "Which coding agents should Continuum connect to?\n")?;
    for (index, agent) in Agent::ALL.iter().enumerate() {
        let status = if detected.contains(agent) {
            "\x1b[92m[x]\x1b[0m"
        } else {
            "[ ]"
        };
        writeln!(output, "  {status} {}. {}", index + 1, agent.name())?;
    }
    write!(
        output,
        "\n  Detected clients are marked [x].\n  Enter numbers (e.g. 1,3), 'none' for binary only, or 'q' to cancel.\n  Press Enter to accept the detected selection.\n"
    )?;
    loop {
        write!(output, "\n  Selection > ")?;
        output.flush()?;
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim();
        match line {
            "" => return Ok(Some(detected.to_vec())),
            "none" => return Ok(Some(Vec::new())),
            "q" => return Ok(None),
            _ => {
                let mut selected = Vec::new();
                let valid = line.split(',').all(|index| {
                    let agent = index
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|number| number.checked_sub(1))
                        .and_then(|index| Agent::ALL.get(index));
                    if let Some(&agent) = agent {
                        if !selected.contains(&agent) {
                            selected.push(agent);
                        }
                        true
                    } else {
                        false
                    }
                });
                if valid {
                    return Ok(Some(selected));
                }
                writeln!(
                    output,
                    "  Enter numbers from 1 to {}, separated by commas.",
                    Agent::ALL.len()
                )?;
            }
        }
    }
}
