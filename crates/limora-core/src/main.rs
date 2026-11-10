fn main() -> std::process::ExitCode {
    match limora_core::cli::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lc: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
