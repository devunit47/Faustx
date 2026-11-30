use std::{env, fs, io, path::PathBuf, process::Command};

#[path = "../../assets/icons/ico.rs"]
mod ico;

const ICON_PATH: &str = "../../assets/icons/faustx.ico";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    embed_build_version();
    println!("cargo:rerun-if-changed={ICON_PATH}");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return Ok(());
    }

    let icon = fs::read(ICON_PATH)?;
    let images: Vec<_> = ico::images(&icon).collect();
    if images.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "ICO has no images").into());
    }

    let mut resources = Vec::new();
    // A .res file starts with a null resource record.
    resource(&mut resources, 0, 0, 0, &[])?;
    let mut group = vec![0, 0, 1, 0];
    group.extend(u16::try_from(images.len())?.to_le_bytes());
    for (index, (metadata, image)) in images.into_iter().enumerate() {
        let id = u16::try_from(index + 1)?;
        resource(&mut resources, 3, id, 0x30, image)?; // RT_ICON
        group.extend(metadata);
        group.extend(id.to_le_bytes());
    }
    resource(&mut resources, 14, 1, 0x30, &group)?; // RT_GROUP_ICON

    let dest = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing Cargo OUT_DIR")?)
        .join("faustx-icon.res");
    fs::write(&dest, resources)?;
    println!("cargo:rustc-link-arg-bin=faustx-app={}", dest.display());
    if env::var("PROFILE").as_deref() == Ok("release") {
        println!("cargo:rustc-link-arg-bin=faustx-app=/PDBALTPATH:%_PDB%");
    }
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

fn resource(out: &mut Vec<u8>, kind: u16, id: u16, flags: u16, data: &[u8]) -> io::Result<()> {
    // The header is 32 bytes with ordinal type/name, neutral language and zero versions.
    out.extend(
        u32::try_from(data.len())
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?
            .to_le_bytes(),
    );
    out.extend(32_u32.to_le_bytes());
    for field in [u16::MAX, kind, u16::MAX, id, 0, 0, flags, 0, 0, 0, 0, 0] {
        out.extend(field.to_le_bytes());
    }
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
    Ok(())
}
