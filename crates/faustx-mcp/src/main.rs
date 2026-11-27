use std::env;
use std::ffi::OsStr;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use faustx_mcp::McpServer;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("faustx-mcp: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let directory = match (args.next(), args.next(), args.next()) {
        (None, None, None) => env::var_os("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map_or_else(|| PathBuf::from(".dev-user-data"), PathBuf::from)
            .join("Faustx"),
        (Some(flag), Some(path), None) if flag == OsStr::new("--data-dir") && !path.is_empty() => {
            PathBuf::from(path)
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "usage: faustx-mcp [--data-dir <path>]",
            ));
        }
    };
    let mut server = McpServer::new(directory)?;
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        if let Some(response) = server.handle_json_line(&line?) {
            writeln!(stdout, "{response}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
