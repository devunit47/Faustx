use std::{
    env, fs,
    io::{self, BufWriter, Write as _},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use log::{Level, LevelFilter, Log, Metadata, Record};

use super::{PathMask, unix_millis, utc};

const SECONDS_PER_DAY: u64 = 86_400;
const RETENTION_DAYS: u64 = 7;
const DISK_LIMIT: u64 = 20_000_000;
const FLUSH_INTERVAL: Duration = Duration::from_secs(1);
const FLUSH_TIMEOUT: Duration = Duration::from_secs(2);
const RECORD_LIMIT: usize = 64 * 1024;
static LOGGER: OnceLock<FileLogger> = OnceLock::new();

struct FileLogger {
    queue: SyncSender<Event>,
    dropped: AtomicUsize,
    mask: PathMask,
    level_override: Option<LevelFilter>,
}

enum Event {
    Line { at: u64, level: Level, text: String },
    Flush(SyncSender<()>),
    Stop,
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
            && ["faustx_app", "faustx_core", "faustx_win32", "faustx_data"]
                .iter()
                .any(|module| {
                    metadata
                        .target()
                        .strip_prefix(module)
                        .is_some_and(|tail| tail.is_empty() || tail.starts_with("::"))
                })
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let message = format!("{}", record.args());
        let message = self.mask.apply(&message);
        let truncated = message.len() > RECORD_LIMIT;
        let message = &message[..message.floor_char_boundary(RECORD_LIMIT.min(message.len()))];
        let message = message.replace(['\r', '\n', '\t', '\u{2028}', '\u{2029}'], " ");
        let level = record.level();
        let module = record.module_path().unwrap_or(record.target());
        let suffix = if truncated { " [truncated]" } else { "" };
        let text = format!("{level} {module} {message}{suffix}");
        if matches!(
            self.queue.try_send(Event::Line {
                at: unix_millis(),
                level,
                text
            }),
            Err(TrySendError::Full(_))
        ) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn flush(&self) {
        let (send, receive) = mpsc::sync_channel(0);
        let mut event = Event::Flush(send);
        let started = Instant::now();
        loop {
            match self.queue.try_send(event) {
                Ok(()) => {
                    let _flushed =
                        receive.recv_timeout(FLUSH_TIMEOUT.saturating_sub(started.elapsed()));
                    break;
                }
                Err(TrySendError::Full(pending)) if started.elapsed() < FLUSH_TIMEOUT => {
                    event = pending;
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    }
}

pub(super) struct Guard(Option<JoinHandle<()>>);

impl Drop for Guard {
    fn drop(&mut self) {
        if let (Some(logger), Some(worker)) = (LOGGER.get(), self.0.take()) {
            log::set_max_level(LevelFilter::Off);
            drop(logger.queue.send(Event::Stop));
            drop(worker.join());
        }
    }
}

pub(super) fn start(directory: Option<PathBuf>, console: bool, verbose: bool) -> io::Result<Guard> {
    let (queue, receive) = mpsc::sync_channel(512);
    let level_override = env::var("FAUSTX_LOG").ok().as_deref().and_then(parse_level);
    let logger = LOGGER.get_or_init(|| FileLogger {
        queue,
        dropped: AtomicUsize::new(0),
        mask: PathMask::from_env(),
        level_override,
    });
    let worker = thread::Builder::new()
        .name("faustx-log".into())
        .spawn(move || write_loop(&receive, directory.as_deref(), console))?;
    if log::set_logger(logger).is_err() {
        return Err(io::Error::other("logger already initialized"));
    }
    set_verbose(verbose);
    Ok(Guard(Some(worker)))
}

fn parse_level(text: &str) -> Option<LevelFilter> {
    text.trim()
        .parse::<LevelFilter>()
        .ok()
        .filter(|level| *level != LevelFilter::Off)
}

pub fn set_verbose(verbose: bool) {
    if let Some(logger) = LOGGER.get() {
        log::set_max_level(logger.level_override.unwrap_or(if verbose {
            LevelFilter::Debug
        } else {
            LevelFilter::Info
        }));
    }
}

pub fn flush() {
    log::logger().flush();
}

fn write_loop(receive: &Receiver<Event>, directory: Option<&Path>, console: bool) {
    if let Some(directory) = directory {
        let result = fs::create_dir_all(directory)
            .and_then(|()| prune_logs(directory, unix_millis(), RETENTION_DAYS, DISK_LIMIT));
        if let Err(error) = result
            && console
        {
            drop(writeln!(
                io::stderr().lock(),
                "Faustx: log maintenance failed ({})",
                error.kind()
            ));
        }
    }
    let mut output: Option<BufWriter<fs::File>> = None;
    let mut next_flush = Instant::now() + FLUSH_INTERVAL;
    let mut day = None;
    loop {
        let flush_now;
        let mut acknowledgement = None;
        match receive.recv_timeout(next_flush.saturating_duration_since(Instant::now())) {
            Ok(Event::Line { at, level, text }) => {
                let date = at / 1000 / SECONDS_PER_DAY;
                if day != Some(date) {
                    flush_output(&mut output);
                    if day.is_some()
                        && let Some(directory) = directory
                    {
                        drop(prune_logs(directory, at, RETENTION_DAYS, DISK_LIMIT));
                    }
                    day = Some(date);
                    output = directory.and_then(|path| {
                        match fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(path.join(log_filename(at)))
                        {
                            Ok(file) => Some(BufWriter::new(file)),
                            Err(error) => {
                                if console {
                                    drop(writeln!(
                                        io::stderr().lock(),
                                        "Faustx: log file unavailable ({})",
                                        error.kind()
                                    ));
                                }
                                None
                            }
                        }
                    });
                }
                let timestamp = utc(at);
                if let Some(writer) = &mut output {
                    drop(writeln!(writer, "{timestamp} {text}"));
                }
                if console {
                    drop(writeln!(io::stderr().lock(), "{timestamp} {text}"));
                }
                flush_now = level <= Level::Warn;
            }
            Ok(Event::Flush(send)) => {
                acknowledgement = Some(send);
                flush_now = true;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => flush_now = true,
            Ok(Event::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                flush_output(&mut output);
                break;
            }
        }
        if flush_now || Instant::now() >= next_flush {
            flush_output(&mut output);
            if let Some(send) = acknowledgement {
                let _acknowledged = send.send(());
            }
            next_flush = Instant::now() + FLUSH_INTERVAL;
        }
    }
}

fn flush_output(output: &mut Option<BufWriter<fs::File>>) {
    let dropped = LOGGER
        .get()
        .map_or(0, |logger| logger.dropped.swap(0, Ordering::Relaxed));
    if let Some(writer) = output {
        if dropped != 0 {
            let timestamp = utc(unix_millis());
            drop(writeln!(
                writer,
                "{timestamp} WARN faustx_app::diagnostics log queue full; dropped={dropped}"
            ));
        }
        drop(writer.flush());
    }
}

fn log_filename(at: u64) -> String {
    let [year, month, day, ..] =
        faustx_win32::utc_components(at).unwrap_or([1970, 1, 1, 0, 0, 0, 0]);
    format!("faustx-{year:04}{month:02}{day:02}.log")
}

pub(super) fn recent_logs(directory: &Path, now: u64, days: u64) -> Vec<PathBuf> {
    (0..days)
        .map(|offset| {
            directory.join(log_filename(
                now.saturating_sub(offset * SECONDS_PER_DAY * 1000),
            ))
        })
        .collect()
}

fn prune_logs(directory: &Path, now: u64, days: u64, limit: u64) -> io::Result<()> {
    let oldest = log_filename(now.saturating_sub(days * SECONDS_PER_DAY * 1000));
    let mut logs = Vec::new();
    let mut first_error = None;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|name| is_log_name(name)) else {
            continue;
        };
        if !entry.file_type()?.is_file() {
            continue;
        }
        if name < oldest.as_str() {
            if let Err(error) = fs::remove_file(entry.path()) {
                first_error.get_or_insert(error);
            }
        } else {
            logs.push((name.to_owned(), entry.metadata()?.len(), entry.path()));
        }
    }
    logs.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut size: u64 = logs.iter().map(|(_, length, _)| *length).sum();
    for (_, length, path) in logs {
        if size <= limit {
            break;
        }
        match fs::remove_file(path) {
            Ok(()) => size = size.saturating_sub(length),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    first_error.map_or(Ok(()), Err)
}

fn is_log_name(name: &str) -> bool {
    name.strip_prefix("faustx-")
        .and_then(|day| day.strip_suffix(".log"))
        .is_some_and(|day| day.len() == 8 && day.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::TestDirectory;

    #[test]
    fn file_names_and_levels() {
        assert_eq!(log_filename(0), "faustx-19700101.log");
        assert_eq!(log_filename(1_709_164_800_000), "faustx-20240229.log");
        for (input, level) in [
            ("error", LevelFilter::Error),
            ("WARN", LevelFilter::Warn),
            ("info", LevelFilter::Info),
            (" debug ", LevelFilter::Debug),
            ("trace", LevelFilter::Trace),
        ] {
            assert_eq!(parse_level(input), Some(level));
        }
        assert_eq!(parse_level("off"), None);
        assert_eq!(parse_level("verbose"), None);
    }

    #[test]
    fn removes_expired_and_then_oldest_by_size() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        for name in [
            "faustx-20240220.log",
            "faustx-20240222.log",
            "faustx-20240228.log",
            "faustx-20240229.log",
            "faustx-other.log",
            "crash-123.txt",
        ] {
            fs::write(directory.0.join(name), b"abc")?;
        }
        prune_logs(&directory.0, 1_709_164_800_000, 7, 50)?;
        assert!(!directory.0.join("faustx-20240220.log").exists());
        assert!(directory.0.join("faustx-20240222.log").exists());
        prune_logs(&directory.0, 1_709_164_800_000, 7, 6)?;
        assert!(!directory.0.join("faustx-20240222.log").exists());
        for name in [
            "faustx-20240228.log",
            "faustx-20240229.log",
            "faustx-other.log",
            "crash-123.txt",
        ] {
            assert!(directory.0.join(name).is_file(), "{name}");
        }
        Ok(())
    }
}
