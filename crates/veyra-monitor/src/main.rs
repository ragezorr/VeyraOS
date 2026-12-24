mod history;
mod metrics;
mod view;
mod window;

fn main() -> std::process::ExitCode {
    match window::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Veyra Monitor: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}
