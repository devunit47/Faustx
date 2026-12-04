use std::{
    env,
    fmt::Write as _,
    fs,
    io::{self, Read as _, Seek as _, SeekFrom, Write as _},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

use faustx_data::Locale;
use faustx_win32::{monitor_dpis, process_memory, windows_version};

use crate::settings::Settings;

mod crash;
mod logger;

pub use crash::{acknowledge, unacknowledged};
pub use logger::set_verbose;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("FAUSTX_BUILD_COMMIT");
const PROFILE: &str = env!("FAUSTX_BUILD_PROFILE");
const LOG_EXPORT_LIMIT: usize = 2_000_000;
static CATALOG: Mutex<Option<String>> = Mutex::new(None);
static GPU: OnceLock<Option<String>> = OnceLock::new();

pub fn run(
    directory: Option<&Path>,
    console: bool,
    verbose: bool,
    app: impl FnOnce() -> std::process::ExitCode,
) -> std::process::ExitCode {
    // A process without a data directory (self-test) never creates a file or a panic report.
    let guard = logger::start(directory.map(log_directory), console, verbose)
        .inspect_err(|error| {
            if console {
                eprintln!("Faustx: logger unavailable ({})", error.kind());
            }
        })
        .ok();
    if let Some(directory) = directory {
        crash::install_panic_hook(log_directory(directory));
    }
    let started = std::time::Instant::now();
    let result = app();
    log::info!(
        "shutdown uptime_ms={} peak_working_set_bytes={:?} success={}",
        started.elapsed().as_millis(),
        process_memory()
            .ok()
            .map(|memory| memory.peak_working_set_bytes),
        result == std::process::ExitCode::SUCCESS,
    );
    drop(guard);
    result
}

pub fn log_directory(data: &Path) -> PathBuf {
    data.join("logs")
}

pub fn catalog_loaded(source: &'static str, cached_at: Option<u64>) {
    let version = faustx_data::Catalog::SCHEMA_VERSION;
    let details = format!("schema={version} source={source} cache_modified_unix={cached_at:?}");
    log::info!("dictionary {details}");
    if let Ok(mut catalog) = CATALOG.lock() {
        *catalog = Some(details);
    }
}

pub fn windows_label() -> String {
    windows_version().map_or_else(
        || "Windows (build unknown)".into(),
        |[major, minor, build]| format!("Windows {major}.{minor}.{build}"),
    )
}

pub fn record_gpu(window: &gpui_kit::Window) {
    GPU.get_or_init(|| {
        let specs = window.gpu_specs()?;
        log::info!("graphics adapter={}", specs.device_name);
        Some(specs.device_name)
    });
}

pub fn environment(locale: Locale) -> String {
    let os = windows_label();
    let monitors = monitor_dpis();
    let gpu = GPU
        .get()
        .and_then(Option::as_deref)
        .unwrap_or("unavailable");
    format!(
        "Faustx {VERSION} commit={COMMIT} profile={PROFILE} os={os} locale={locale:?} monitors={} dpi={monitors:?} gpu={gpu}",
        monitors.len(),
    )
}

fn unix_millis() -> u64 {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn utc(at: u64) -> String {
    let [year, month, day, hour, minute, second, millis] =
        faustx_win32::utc_components(at).unwrap_or([1970, 1, 1, 0, 0, 0, 0]);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

#[derive(Default)]
struct PathMask(Vec<(String, &'static str)>);

impl PathMask {
    fn from_env() -> Self {
        Self::new(
            env::var("USERPROFILE").ok().as_deref(),
            env::var("LOCALAPPDATA").ok().as_deref(),
        )
    }

    fn new(user: Option<&str>, local: Option<&str>) -> Self {
        let mut prefixes: Vec<_> = [(local, "%LOCALAPPDATA%"), (user, "%USERPROFILE%")]
            .into_iter()
            .filter_map(|(value, alias)| {
                let value = value?.trim_end_matches(['/', '\\']);
                (!value.is_empty()).then(|| (value.to_owned(), alias))
            })
            .collect();
        prefixes.sort_by_key(|(prefix, _)| std::cmp::Reverse(prefix.len()));
        Self(prefixes)
    }

    fn apply(&self, text: &str) -> String {
        let mut result = String::with_capacity(text.len());
        let mut start = 0;
        while start < text.len() {
            let rest = &text[start..];
            let path = self.0.iter().find(|(prefix, _)| {
                let len = prefix.len();
                let Some(candidate) = rest.get(..len) else {
                    return false;
                };
                // On Windows both slash forms and ASCII case variants identify the same path.
                candidate.bytes().zip(prefix.bytes()).all(|(a, b)| {
                    a.eq_ignore_ascii_case(&b) || (b"/\\".contains(&a) && b"/\\".contains(&b))
                }) && rest[len..].chars().next().is_none_or(|ch| {
                    matches!(
                        ch,
                        '/' | '\\' | ':' | '"' | '\'' | ')' | ']' | ',' | ';' | '>'
                    ) || ch.is_whitespace()
                })
            });
            if let Some((prefix, alias)) = path {
                result.push_str(alias);
                start += prefix.len();
            } else if let Some(ch) = rest.chars().next() {
                result.push(ch);
                start += ch.len_utf8();
            }
        }
        result
    }
}

pub fn issue_url(repository: Option<&str>, version: &str, os: &str) -> Option<String> {
    let repo = repository.filter(|repo| faustx_core::releases::valid_repository(repo))?;
    Some(format!(
        "https://github.com/{repo}/issues/new?template=bug_report.yml&version={}&os={}",
        encode_query_value(version),
        encode_query_value(os),
    ))
}

fn encode_query_value(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _written = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

pub fn save(data: &Path, settings: &Settings, warnings: &[String]) -> io::Result<PathBuf> {
    logger::flush();
    let now = unix_millis();
    let mask = PathMask::from_env();
    let directory = log_directory(data);
    let catalog = CATALOG.lock().ok().and_then(|catalog| catalog.clone());
    let mut output = format!(
        "送信前に内容を確認し、公開したくない情報を削除してください。\n\
         Review this file and remove anything private before attaching it to an issue.\n\n\
         [Environment]\n{}\n{}\ncurrent_memory={}\n\n[Current warnings]\n",
        environment(settings.locale),
        catalog
            .as_deref()
            .unwrap_or("dictionary loading or unavailable"),
        process_memory().map_or_else(|_| "unavailable".into(), |memory| memory.to_string()),
    );
    if warnings.is_empty() {
        output.push_str("(none)\n");
    } else {
        for warning in warnings {
            let _written = writeln!(output, "{warning}");
        }
    }
    output.push_str("\n[Crash reports]\n");
    let mut crashes = crash::files(&directory)?;
    crashes.reverse();
    append_tails(&mut output, crashes, usize::MAX)?;
    output.push_str("\n[Logs · latest 3 UTC days]\n");
    append_tails(
        &mut output,
        logger::recent_logs(&directory, now, 3),
        LOG_EXPORT_LIMIT,
    )?;
    output.push_str("\n[settings.json · redacted]\n");
    output.push_str(&settings_json(settings, &mask)?);
    output.push('\n');

    let reports = data.join("diagnostics");
    fs::create_dir_all(&reports)?;
    let timestamp = utc(now).replace(['-', ':', '.'], "");
    write_new(
        &reports,
        &format!("faustx-diagnostics-{timestamp}"),
        &mask.apply(&output),
    )
}

fn append_tails(output: &mut String, newest_first: Vec<PathBuf>, limit: usize) -> io::Result<()> {
    let mut remaining = limit;
    let mut entries = Vec::new();
    for path in newest_first {
        if remaining == 0 {
            break;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let heading = format!("--- {name} ---\n");
        let Some(capacity) = remaining.checked_sub(heading.len() + 1) else {
            break;
        };
        let Some((content, clipped)) = read_tail(&path, capacity)? else {
            continue;
        };
        // The heading and terminating line break count against the same byte limit.
        remaining -= heading.len() + content.len() + 1;
        entries.push((heading, content));
        if clipped {
            break;
        }
    }
    for (heading, content) in entries.into_iter().rev() {
        output.push_str(&heading);
        output.push_str(&content);
        output.push('\n');
    }
    Ok(())
}

fn read_tail(path: &Path, limit: usize) -> io::Result<Option<(String, bool)>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => metadata,
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let start = metadata.len().saturating_sub(limit as u64);
    let mut file = fs::File::open(path)?;
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(limit as u64).read_to_end(&mut bytes)?;
    let offset = if start == 0 {
        0
    } else {
        bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |index| index + 1)
    };
    let text = String::from_utf8_lossy(&bytes[offset..]);
    let end = text.floor_char_boundary(limit.min(text.len()));
    Ok(Some((text[..end].to_owned(), start != 0)))
}

fn settings_json(settings: &Settings, mask: &PathMask) -> serde_json::Result<String> {
    use serde_json::{Value, json};

    // Copy known typed fields only. Free-form values and future fields need an explicit review.
    let serialized = serde_json::to_value(settings)?;
    let mut redacted = serde_json::Map::new();
    if let Some(fields) = serialized.as_object() {
        for (name, value) in fields {
            let visible = match (name.as_str(), value) {
                (_, Value::Bool(_) | Value::Number(_) | Value::Null)
                | (
                    "game"
                    | "locale"
                    | "window_size"
                    | "price_window_size"
                    | "price_window_height"
                    | "listing_card_size"
                    | "copy_mode"
                    | "minimize_behavior"
                    | "position_mode"
                    | "toast_corner"
                    | "saved_trade_status"
                    | "saved_corrupted"
                    | "chat_mode"
                    | "diagnostics",
                    _,
                ) => value.clone(),
                ("client_log_path", Value::String(path)) => masked_setting_path(path, mask),
                ("alert_sounds", Value::Object(paths)) => Value::Object(
                    paths
                        .iter()
                        .map(|(key, value)| {
                            (
                                key.clone(),
                                value
                                    .as_str()
                                    .map_or(Value::Null, |path| masked_setting_path(path, mask)),
                            )
                        })
                        .collect(),
                ),
                ("updates", _) => json!({
                    "repository": value["repository"].as_str().map(|_| "[redacted]"),
                    "check_on_startup": value["check_on_startup"],
                }),
                _ => json!("[redacted]"),
            };
            redacted.insert(name.clone(), visible);
        }
    }
    serde_json::to_string_pretty(&redacted)
}

fn masked_setting_path(path: &str, mask: &PathMask) -> serde_json::Value {
    let masked = mask.apply(path);
    let prefix = ["%LOCALAPPDATA%", "%USERPROFILE%"]
        .into_iter()
        .find(|prefix| masked.starts_with(prefix))
        .unwrap_or_default();
    serde_json::Value::String(format!("{prefix}[redacted path]"))
}

fn write_new(directory: &Path, stem: &str, text: &str) -> io::Result<PathBuf> {
    for sequence in 0_u32.. {
        let path = directory.join(if sequence == 0 {
            format!("{stem}.txt")
        } else {
            format!("{stem}-{sequence}.txt")
        });
        let mut file = match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let result = file
            .write_all(text.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = result {
            drop(fs::remove_file(&path));
            return Err(error);
        }
        return Ok(path);
    }
    Err(io::Error::other("diagnostic filename sequence exhausted"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::TestDirectory;

    #[test]
    fn masks_paths_longest_first_with_windows_separators() {
        let mask = PathMask::new(
            Some(r"C:\Users\Someone"),
            Some(r"C:\Users\Someone\AppData\Local\"),
        );
        assert_eq!(
            mask.apply(r"at c:/USERS/someone/AppData/Local/Faustx; C:\Users\Someone\foo; C:\Users\SomeoneElse"),
            r"at %LOCALAPPDATA%/Faustx; %USERPROFILE%\foo; C:\Users\SomeoneElse",
        );
    }

    #[test]
    fn settings_mask_hides_free_text_and_repo_but_keeps_diagnostic_preferences() -> io::Result<()> {
        let mut settings: Settings = serde_json::from_value(serde_json::json!({
            "client_log_path": r"C:\User\PrivateCharacter\Client.txt",
            "client_log_paths": {"poe2": r"D:\OtherUser\Client.txt"},
            "chat_shortcuts": [{
                "name": "PrivateCharacter", "command": "@PrivateCharacter hello"
            }],
            "updates": {"repository": "PrivateCharacter/repo"}
        }))?;
        assert!(!settings.diagnostics.verbose_log);
        settings.diagnostics.verbose_log = true;
        let result = settings_json(&settings, &PathMask::new(Some(r"C:\User"), None))?;
        assert!(result.contains("%USERPROFILE%[redacted path]"));
        assert!(!result.contains("PrivateCharacter"));
        assert!(!result.contains("OtherUser"));
        assert!(!result.contains("Client.txt"));
        assert!(result.contains("\"verbose_log\": true"));
        assert!(result.contains("\"schema_version\": 1"));
        Ok(())
    }

    #[test]
    fn diagnostic_export_includes_recent_log_tail_and_crash() -> io::Result<()> {
        let data = TestDirectory::new()?;
        let logs = log_directory(&data.0);
        fs::create_dir_all(&logs)?;
        let days = logger::recent_logs(&logs, unix_millis(), 4);
        fs::write(
            &days[0],
            format!("{}\nnewest\n", "x".repeat(LOG_EXPORT_LIMIT)),
        )?;
        fs::write(&days[1], "yesterday\n")?;
        fs::write(&days[3], "out of range\n")?;
        fs::write(logs.join("crash-123.txt"), "panic fixture\n")?;
        let report = save(&data.0, &Settings::default(), &["fixture warning".into()])?;
        let output = fs::read_to_string(report)?;
        let logs = output
            .split("[Logs · latest 3 UTC days]\n")
            .nth(1)
            .and_then(|text| text.split("\n[settings.json").next())
            .ok_or_else(|| io::Error::other("missing log section"))?;
        assert!(logs.len() <= LOG_EXPORT_LIMIT);
        assert!(logs.contains("newest"));
        assert!(!logs.contains("yesterday"));
        assert!(!output.contains("out of range"));
        assert!(output.contains("fixture warning"));
        assert!(output.contains("panic fixture"));
        assert!(output.starts_with("送信前"));
        assert!(
            output
                .lines()
                .any(|line| line.starts_with("Review this file"))
        );
        assert!(output.lines().any(|line| line == "[Environment]"));
        Ok(())
    }

    #[test]
    fn issue_url_encodes_prefills_and_validates_repo() {
        assert_eq!(
            issue_url(Some("owner/faustx"), "v1+dirty", "Windows (日本)"),
            Some("https://github.com/owner/faustx/issues/new?template=bug_report.yml&version=v1%2Bdirty&os=Windows%20%28%E6%97%A5%E6%9C%AC%29".into()),
        );
        assert_eq!(issue_url(None, "1", "Windows"), None);
        assert_eq!(issue_url(Some("owner/../private"), "1", "Windows"), None);
    }
}
