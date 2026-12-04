use std::{env, fs, io, path::PathBuf};

const LANGUAGE: u16 = 0x0409;
const CODE_PAGE: u16 = 0x04b0;
const MANIFEST_HEADER: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}" />
    </application>
  </compatibility>
"#;

pub fn embed(
    binary: &str,
    description: &str,
    manifest_additions: &str,
    extra_resources: impl FnOnce(&mut Vec<u8>) -> Result<(), Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../windows_resources.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return Ok(());
    }

    let mut resources = Vec::new();
    resource(&mut resources, 0, 0, 0, 0, &[])?; // Required null record.
    extra_resources(&mut resources)?;
    let version = version_info(binary, description)?;
    resource(&mut resources, 16, 1, 0x30, LANGUAGE, &version)?; // RT_VERSION
    let manifest = format!("{MANIFEST_HEADER}{manifest_additions}</assembly>\n");
    resource(&mut resources, 24, 1, 0x30, 0, manifest.as_bytes())?; // RT_MANIFEST

    let dest =
        PathBuf::from(env::var_os("OUT_DIR").ok_or("missing Cargo OUT_DIR")?).join("faustx.res");
    fs::write(&dest, resources)?;
    // The manifest already lives in the resource with the EXE's reserved ID.
    println!("cargo:rustc-link-arg-bin={binary}=/MANIFEST:NO");
    println!("cargo:rustc-link-arg-bin={binary}={}", dest.display());
    if env::var("PROFILE").as_deref() == Ok("release") {
        println!("cargo:rustc-link-arg-bin={binary}=/PDBALTPATH:%_PDB%");
    }
    Ok(())
}

pub fn resource(
    out: &mut Vec<u8>,
    kind: u16,
    id: u16,
    flags: u16,
    language: u16,
    data: &[u8],
) -> io::Result<()> {
    out.extend(
        u32::try_from(data.len())
            .map_err(io::Error::other)?
            .to_le_bytes(),
    );
    out.extend(32_u32.to_le_bytes());
    for field in [
        u16::MAX,
        kind,
        u16::MAX,
        id,
        0,
        0,
        flags,
        language,
        0,
        0,
        0,
        0,
    ] {
        out.extend(field.to_le_bytes());
    }
    out.extend(data);
    align(out);
    Ok(())
}

fn version_info(binary: &str, description: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let major = env::var("CARGO_PKG_VERSION_MAJOR")?.parse::<u16>()?;
    let minor = env::var("CARGO_PKG_VERSION_MINOR")?.parse::<u16>()?;
    let patch = env::var("CARGO_PKG_VERSION_PATCH")?.parse::<u16>()?;
    let major_minor = (u32::from(major) << 16) | u32::from(minor);
    let patch_word = u32::from(patch) << 16;
    let fixed: Vec<_> = [
        0xfeef_04bd, // Signature
        0x0001_0000, // Structure version
        major_minor,
        patch_word, // File version
        major_minor,
        patch_word, // Product version
        0x3f,
        0,           // File flags mask and flags
        0x0004_0004, // VOS_NT_WINDOWS32
        1,
        0, // VFT_APP and subtype
        0,
        0, // File date
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let strings = [
        ("CompanyName", "Faustx Contributors"),
        ("FileDescription", description),
        ("FileVersion", &format!("{major}.{minor}.{patch}.0")),
        ("InternalName", binary),
        ("OriginalFilename", &format!("{binary}.exe")),
        ("ProductName", "Faustx"),
        ("ProductVersion", &env::var("CARGO_PKG_VERSION")?),
        ("LegalCopyright", "Dual-licensed under MIT OR Apache-2.0"),
    ]
    .into_iter()
    .map(|(key, text)| {
        let value = utf16_z(text);
        version_block(key, 1, value.len() / 2, &value, &[])
    })
    .collect::<io::Result<Vec<_>>>()?;
    let table = version_block(
        &format!("{LANGUAGE:04X}{CODE_PAGE:04X}"),
        1,
        0,
        &[],
        &strings,
    )?;
    let string_info = version_block("StringFileInfo", 1, 0, &[], &[table])?;
    let translation: Vec<_> = [LANGUAGE, CODE_PAGE]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let translation = version_block("Translation", 0, translation.len(), &translation, &[])?;
    let var_info = version_block("VarFileInfo", 1, 0, &[], &[translation])?;
    Ok(version_block(
        "VS_VERSION_INFO",
        0,
        fixed.len(),
        &fixed,
        &[string_info, var_info],
    )?)
}

fn version_block(
    key: &str,
    kind: u16,
    value_length: usize,
    value: &[u8],
    children: &[Vec<u8>],
) -> io::Result<Vec<u8>> {
    let mut block = Vec::new();
    for field in [
        0,
        u16::try_from(value_length).map_err(io::Error::other)?,
        kind,
    ] {
        block.extend(field.to_le_bytes());
    }
    block.extend(utf16_z(key));
    if !value.is_empty() {
        align(&mut block);
        block.extend(value);
    }
    for child in children {
        align(&mut block);
        block.extend(child);
    }
    let length = u16::try_from(block.len()).map_err(io::Error::other)?;
    block[..2].copy_from_slice(&length.to_le_bytes());
    Ok(block)
}

fn utf16_z(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn align(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.len().next_multiple_of(4), 0);
}
