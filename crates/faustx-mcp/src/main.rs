use std::env;
use std::ffi::OsStr;
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use faustx_mcp::McpServer;

const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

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
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        if (&mut stdin)
            .take(MAX_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        } else if line.len() > MAX_LINE_BYTES {
            stdin.skip_until(b'\n')?;
            line.clear();
        }
        // Empty, oversized and ill-formed UTF-8 lines are parse errors.
        if let Some(response) =
            server.handle_json_line(std::str::from_utf8(&line).unwrap_or_default())
        {
            writeln!(stdout, "{response}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
