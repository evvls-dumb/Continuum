use std::process::ExitCode;

fn main() -> ExitCode {
    match continuum_mcp::cli::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("continuum: {error}");
            ExitCode::FAILURE
        }
    }
}
