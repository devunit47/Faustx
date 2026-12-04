#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
use std::{ffi::OsString, io::ErrorKind, process::ExitCode};

#[cfg(windows)]
use desktop::Surface;
#[cfg(windows)]
use faustx_win32::single_instance::{Activation, NAME, SingleInstance};
#[cfg(windows)]
use settings::{Settings, StartupBehavior};

#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod diagnostics;
#[cfg(windows)]
mod listing_sort;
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
fn system_proxy_provider() -> faustx_core::http::SystemProxyProvider {
    use faustx_core::http::SystemProxySettings;

    std::sync::Arc::new(|| {
        faustx_win32::read_system_proxy().map(|settings| SystemProxySettings {
            enabled: settings.enabled,
            server: settings.server,
            override_list: settings.override_list,
        })
    })
}

#[cfg(windows)]
fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let self_test = args.iter().any(|arg| arg == "--self-test");
    let console = self_test || args.iter().any(|arg| arg == "--console");
    if console {
        faustx_win32::attach_parent_console();
    }
    if self_test {
        return diagnostics::run(None, true, false, || {
            desktop::run(None, None, Settings::load(None), None)
        });
    }

    let startup = StartupArg::from_args(&args);
    let (commands, events) = futures::channel::mpsc::unbounded();
    let _instance = match SingleInstance::acquire(NAME, startup.activation(), commands.clone()) {
        Ok(Some(instance)) => instance,
        Ok(None) => return ExitCode::SUCCESS,
        Err(error) => {
            let directory = faustx_win32::app_data_directory();
            return diagnostics::run(
                Some(&directory),
                console || cfg!(debug_assertions),
                false,
                || {
                    log::error!("could not initialize the single-instance window: {error}");
                    ExitCode::FAILURE
                },
            );
        }
    };
    let data_dir = faustx_win32::app_data_directory();
    let (mut settings, mut first_run) = Settings::load_with_first_run(Some(&data_dir));
    let verbose = settings.0.diagnostics.verbose_log;
    diagnostics::run(
        Some(&data_dir),
        console || cfg!(debug_assertions),
        verbose,
        || {
            if first_run
                && settings.1.is_none()
                && let Err(error) = settings.0.save_first_run(&data_dir)
            {
                if error.kind() == ErrorKind::AlreadyExists {
                    (settings, first_run) = Settings::load_with_first_run(Some(&data_dir));
                } else {
                    log::warn!("could not record first launch: {}", error.kind());
                }
            }
            let surface = startup.surface(first_run, settings.0.startup_behavior);
            desktop::run(
                surface,
                Some(data_dir.clone()),
                settings,
                Some((commands, events)),
            )
        },
    )
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug)]
enum StartupArg {
    Default,
    Show,
    Price,
    Tray,
}

#[cfg(windows)]
impl StartupArg {
    fn from_args(args: &[OsString]) -> Self {
        for (flag, startup) in [
            ("--price-check", Self::Price),
            ("--show", Self::Show),
            ("--tray", Self::Tray),
        ] {
            if args.iter().any(|arg| arg == flag) {
                return startup;
            }
        }
        Self::Default
    }

    fn surface(self, first_run: bool, behavior: StartupBehavior) -> Option<Surface> {
        match self {
            Self::Price => Some(Surface::Price),
            Self::Show => Some(Surface::Main),
            Self::Default if first_run || behavior == StartupBehavior::ShowMain => {
                Some(Surface::Main)
            }
            Self::Default | Self::Tray => None,
        }
    }

    fn activation(self) -> Option<Activation> {
        match self {
            Self::Price => Some(Activation::Price),
            Self::Default | Self::Show => Some(Activation::Main),
            Self::Tray => None,
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn startup_surface_honors_cli_first_run_and_saved_preference() {
        for (flags, first_run, behavior, expected) in [
            (&[][..], true, StartupBehavior::Tray, Some(Surface::Main)),
            (&[][..], false, StartupBehavior::Tray, None),
            (
                &[][..],
                false,
                StartupBehavior::ShowMain,
                Some(Surface::Main),
            ),
            (&["--tray"][..], true, StartupBehavior::ShowMain, None),
            (
                &["--show"][..],
                false,
                StartupBehavior::Tray,
                Some(Surface::Main),
            ),
            (
                &["--show", "--price-check"][..],
                true,
                StartupBehavior::ShowMain,
                Some(Surface::Price),
            ),
        ] {
            let args: Vec<_> = flags.iter().map(OsString::from).collect();
            assert_eq!(
                StartupArg::from_args(&args).surface(first_run, behavior),
                expected
            );
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("Faustx のオーバーレイは Windows 専用です。");
    std::process::ExitCode::FAILURE
}
