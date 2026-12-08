//! Process entry point.
//!
//! Everything else lives in the library so it can be tested directly; `main`
//! only decides the exit code and keeps the terminal in a clean state.

use std::process::ExitCode;

fn main() -> ExitCode {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("error: cannot start the async runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    let code = match runtime.block_on(nico_agents::cli::main()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            nico_agents::cli::FAILURE
        }
    };
    // A drained runtime keeps `serve`'s shutdown path honest: no task is
    // abandoned mid-write when the process is about to exit.
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
