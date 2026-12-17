use std::process::ExitCode;

fn main() -> ExitCode {
    match penny_pilot_server::configure() {
        Ok(application) => application.run(),
        Err(error) => {
            eprintln!("penny-pilot: {error:#}");
            ExitCode::FAILURE
        }
    }
}
