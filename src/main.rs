fn main() -> std::process::ExitCode {
    match limora::app::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("limora: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
