#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod diagnostics;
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
    let self_test = args.iter().any(|arg| arg == "--self-test");
    let console = self_test || args.iter().any(|arg| arg == "--console");
    if console {
        faustx_win32::attach_parent_console();
    }
    let startup = if args.iter().any(|arg| arg == "--price-check") {
        Some(desktop::Surface::Price)
    } else if args.iter().any(|arg| arg == "--show") {
        Some(desktop::Surface::Main)
    } else {
        None
    };
    let data_dir = (!self_test).then(faustx_win32::app_data_directory);
    let settings = settings::Settings::load(data_dir.as_deref());
    let verbose = settings.0.diagnostics.verbose_log;
    diagnostics::run(
        data_dir.as_deref(),
        console || cfg!(debug_assertions),
        verbose,
        || desktop::run(self_test, startup, data_dir.clone(), settings),
    )
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("Faustx のオーバーレイは Windows 専用です。");
    std::process::ExitCode::FAILURE
}
