use std::{env, fs, io, process::Command};

#[path = "../../assets/icons/ico.rs"]
mod ico;
#[path = "../windows_resources.rs"]
mod windows_resources;

const ICON_PATH: &str = "../../assets/icons/faustx.ico";
// Retain the settings from GPUI's Windows manifest, including the side-by-side
// assembly required for its TaskDialogIndirect import.
const GPUI_MANIFEST: &str = r#"  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <heapType xmlns="http://schemas.microsoft.com/SMI/2020/WindowsSettings">SegmentHeap</heapType>
    </windowsSettings>
  </application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
                        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" />
    </dependentAssembly>
  </dependency>
"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    embed_build_version();
    println!("cargo:rerun-if-changed={ICON_PATH}");
    windows_resources::embed(
        "faustx-app",
        "Faustx - Path of Exile Trade Overlay",
        GPUI_MANIFEST,
        embed_icon,
    )
}

fn embed_icon(resources: &mut Vec<u8>) -> Result<(), Box<dyn std::error::Error>> {
    let icon = fs::read(ICON_PATH)?;
    let images: Vec<_> = ico::images(&icon).collect();
    if images.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "ICO has no images").into());
    }

    let mut group = vec![0, 0, 1, 0];
    group.extend(u16::try_from(images.len())?.to_le_bytes());
    for (index, (metadata, image)) in images.into_iter().enumerate() {
        let id = u16::try_from(index + 1)?;
        windows_resources::resource(resources, 3, id, 0x30, 0, image)?; // RT_ICON
        group.extend(metadata);
        group.extend(id.to_le_bytes());
    }
    windows_resources::resource(resources, 14, 1, 0x30, 0, &group)?; // RT_GROUP_ICON
    Ok(())
}

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(["-C", "../.."])
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn embed_build_version() {
    println!("cargo:rerun-if-env-changed=FAUSTX_BUILD_COMMIT");
    let profile = env::var("PROFILE").unwrap_or_else(|_| "unknown".into());
    println!("cargo:rustc-env=FAUSTX_BUILD_PROFILE={profile}");
    if let Ok(value) = env::var("FAUSTX_BUILD_COMMIT") {
        let value = value.trim();
        if !value.is_empty() && !value.chars().any(char::is_control) {
            println!("cargo:rustc-env=FAUSTX_BUILD_COMMIT={value}");
            return;
        }
    }
    let repo = std::path::Path::new("../..");
    for directory in ["../../crates", "../../docs", "../../.github"] {
        if std::path::Path::new(directory).is_dir() {
            println!("cargo:rerun-if-changed={directory}");
        }
    }
    // Resolve git paths through git itself: HEAD/index are per worktree, refs may be shared.
    let reference = git(&["symbolic-ref", "-q", "HEAD"]);
    for entry in ["HEAD", "index", "packed-refs"]
        .into_iter()
        .chain(reference.as_deref().map(str::trim))
    {
        if let Some(path) =
            git(&["rev-parse", "--git-path", entry]).map(|path| repo.join(path.trim()))
            && path.is_file()
        {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    let files = git(&["ls-files", "-z", "--", ":!crates", ":!docs", ":!.github"]);
    for file in files
        .as_deref()
        .unwrap_or_default()
        .split('\0')
        .filter(|file| !file.is_empty())
    {
        if !file.chars().any(char::is_control) {
            println!("cargo:rerun-if-changed={}", repo.join(file).display());
        }
    }
    let commit = git(&["rev-parse", "--short=12", "HEAD"])
        .zip(git(&["status", "--porcelain", "--untracked-files=normal"]))
        .map_or_else(
            || "unknown".into(),
            |(sha, status)| {
                let dirty = if status.is_empty() { "" } else { "-dirty" };
                format!("{}{dirty}", sha.trim())
            },
        );
    println!("cargo:rustc-env=FAUSTX_BUILD_COMMIT={commit}");
}
