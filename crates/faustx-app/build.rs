use std::{env, fs, io, path::PathBuf};

#[path = "../../assets/icons/ico.rs"]
mod ico;

const ICON_PATH: &str = "../../assets/icons/faustx.ico";

fn main() -> Result<(), Box<dyn std::error::Error>> {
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
    Ok(())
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
