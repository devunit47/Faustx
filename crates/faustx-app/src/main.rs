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
    let startup = if args.iter().any(|arg| arg == "--price-check") {
        Some(desktop::Surface::Price)
    } else if args.iter().any(|arg| arg == "--show") {
        Some(desktop::Surface::Main)
    } else {
        None
    };
    desktop::run(args.iter().any(|arg| arg == "--self-test"), startup)
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("Faustx のオーバーレイは Windows 専用です。");
    std::process::ExitCode::FAILURE
}
