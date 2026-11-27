#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod model;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod theme;
#[cfg(windows)]
mod worker;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    desktop::run(
        args.iter().any(|arg| arg == "--self-test"),
        args.iter().any(|arg| arg == "--show"),
    )
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("Faustx のオーバーレイは Windows 専用です。");
    std::process::ExitCode::FAILURE
}
