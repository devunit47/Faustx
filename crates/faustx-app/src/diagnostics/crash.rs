use std::{
    backtrace::Backtrace,
    fmt::Write as _,
    fs, io, panic,
    path::{Path, PathBuf},
};

use faustx_win32::{NativeStack, capture_native_stack};

use super::{COMMIT, PROFILE, PathMask, VERSION, unix_millis, utc, write_new};

pub fn install_panic_hook(directory: PathBuf) {
    let previous = panic::take_hook();
    let mask = PathMask::from_env();
    panic::set_hook(Box::new(move |info| {
        let now = unix_millis();
        let thread = std::thread::current();
        // A dynamically formatted panic can include arbitrary input from JSON or the clipboard.
        let message = info
            .payload()
            .downcast_ref::<&'static str>()
            .copied()
            .unwrap_or("[dynamic panic message redacted]");
        let location = info.location().map_or_else(
            || "unknown".into(),
            |location| {
                format!(
                    "{}:{}:{}",
                    location.file(),
                    location.line(),
                    location.column()
                )
            },
        );
        let report = format_report(
            now,
            thread.name().unwrap_or("unnamed"),
            message,
            &location,
            &capture_native_stack(),
            &Backtrace::force_capture().to_string(),
        );
        let result = fs::create_dir_all(&directory).and_then(|()| {
            write_new(
                &directory,
                &format!("crash-{}", now / 1000),
                &mask.apply(&report),
            )
        });
        log::error!(
            "panic thread={} location={} message={} report_saved={}",
            thread.name().unwrap_or("unnamed"),
            location,
            message,
            result.is_ok(),
        );
        super::logger::flush();
        previous(info);
    }));
}

fn format_report(
    at: u64,
    thread: &str,
    message: &str,
    location: &str,
    stack: &NativeStack,
    backtrace: &str,
) -> String {
    let mut output = format!(
        "Faustx {VERSION} commit={COMMIT} profile={PROFILE}\n\
         time={}\nthread={thread}\nlocation={location}\nmessage={message}\n\
         executable_base={:#x}\n\n[Native frames]\n",
        utc(at),
        stack.image_base,
    );
    for (index, frame) in stack.frames.iter().enumerate() {
        let module = frame.module.as_deref().unwrap_or("<unknown module>");
        if let Some(offset) = frame.offset {
            let _written = writeln!(
                output,
                "#{index:02} {module}+{offset:#x} ({:#x})",
                frame.address
            );
        } else {
            let _written = writeln!(output, "#{index:02} {module} ({:#x})", frame.address);
        }
    }
    let _written = writeln!(output, "\n[Rust backtrace]\n{backtrace}");
    output
}

pub(super) fn files(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut reports = Vec::new();
    for entry in entries {
        let entry = entry?;
        if let Some(id) = entry.file_name().to_str().and_then(id)
            && entry.file_type()?.is_file()
        {
            reports.push((id, entry.path()));
        }
    }
    reports.sort_unstable_by_key(|(id, _)| *id);
    Ok(reports.into_iter().map(|(_, path)| path).collect())
}

fn id(name: &str) -> Option<(u64, u32)> {
    let stem = name.strip_prefix("crash-")?.strip_suffix(".txt")?;
    if let Some((unix, sequence)) = stem.split_once('-') {
        Some((unix.parse().ok()?, sequence.parse().ok()?))
    } else {
        Some((stem.parse().ok()?, 0))
    }
}

fn marker(path: &Path) -> PathBuf {
    path.with_extension("seen")
}

pub fn unacknowledged(directory: &Path) -> io::Result<Vec<PathBuf>> {
    Ok(files(directory)?
        .into_iter()
        .filter(|path| !marker(path).is_file())
        .collect())
}

pub fn acknowledge(reports: Vec<PathBuf>) {
    for report in reports {
        if let Err(error) = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(marker(&report))
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            log::warn!("could not mark crash notification viewed: {}", error.kind());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::TestDirectory;
    use faustx_win32::NativeFrame;

    #[test]
    fn report_contains_image_base_and_each_modules_relative_offset() {
        let stack = NativeStack {
            image_base: 0x1000,
            frames: vec![NativeFrame {
                address: 0x1234,
                module: Some("faustx-app.exe".into()),
                offset: Some(0x234),
            }],
        };
        let report = format_report(0, "main", "fixture", "app.rs:1:2", &stack, "force-captured");
        for snippet in [
            "time=1970-01-01T00:00:00.000Z",
            "thread=main",
            "location=app.rs:1:2",
            "message=fixture",
            "executable_base=0x1000",
            "faustx-app.exe+0x234 (0x1234)",
            "[Rust backtrace]\nforce-captured",
        ] {
            assert!(report.contains(snippet), "{snippet}");
        }
        assert!(report.lines().any(|line| line == "executable_base=0x1000"));
    }

    #[test]
    fn acknowledges_only_seen_crashes_and_preserves_report_files() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let first = write_new(&directory.0, "crash-1234", "first")?;
        let second = write_new(&directory.0, "crash-1234", "second")?;
        fs::write(directory.0.join("crash-other.txt"), "unrelated")?;
        assert_eq!(
            unacknowledged(&directory.0)?,
            [first.clone(), second.clone()]
        );
        acknowledge(vec![first.clone()]);
        assert_eq!(unacknowledged(&directory.0)?, std::slice::from_ref(&second));
        assert_eq!(files(&directory.0)?, [first.clone(), second]);
        assert_eq!(fs::read_to_string(first)?, "first");
        Ok(())
    }
}
