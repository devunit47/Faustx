use super::*;
use crate::CrossLocaleIndex;
use std::sync::atomic::{AtomicU64, Ordering};

struct TestDirectory(std::path::PathBuf);

impl TestDirectory {
    fn new() -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "faustx-catalog-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

#[test]
fn mapped_round_trip_and_lookup_match_the_editable_catalog() -> io::Result<()> {
    let dir = TestDirectory::new()?;
    let path = dir.0.join("catalog.bin");
    let mut catalog = Catalog::builtin_seed();
    catalog.items.push(catalog.items[0].clone());
    CompiledCatalog::write_to_path(&catalog, &path)?;
    let mapped = CompiledCatalog::open_mapped(&path)?;
    assert_eq!(mapped.to_catalog(), catalog);
    let legacy = CrossLocaleIndex::new(&catalog);
    for query in [
        " ",
        "headhunter",
        "ＨＥＡＤ",
        "hunter",
        "head 革",
        "ﾍｯﾄﾞﾊﾝﾀｰ",
        "life",
        "orb",
        "div",
        "not-found",
    ] {
        for kind in [
            None,
            Some(LookupKind::Item),
            Some(LookupKind::Stat),
            Some(LookupKind::Currency),
        ] {
            for game in [None, Some(GameVersion::Poe1), Some(GameVersion::Poe2)] {
                for limit in [0, 1, usize::MAX] {
                    let request = LookupRequest {
                        query: query.into(),
                        kind,
                        game,
                        limit: Some(limit),
                    };
                    assert_eq!(
                        mapped.lookup_with_count(&request),
                        legacy.lookup_with_count(&request)
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn rejects_bad_versions_truncation_and_invalid_utf8_or_references() -> io::Result<()> {
    let dir = TestDirectory::new()?;
    let path = dir.0.join("catalog.bin");
    let bytes = encode(&Catalog::builtin_seed())?;
    let refs = HEADER_LEN
        + (0..REFS)
            .map(|section| word(&bytes, section + 3) as usize)
            .sum::<usize>();
    for (offset, value) in [(0, 0), (4, 0), (8, 0), (HEADER_LEN, 255), (refs + 3, 255)] {
        let mut corrupt = bytes.clone();
        corrupt[offset] = value;
        fs::write(&path, corrupt)?;
        assert!(
            CompiledCatalog::open_mapped(&path).is_err(),
            "offset {offset}"
        );
    }
    fs::write(&path, &bytes[..bytes.len() - 1])?;
    assert!(CompiledCatalog::open_mapped(&path).is_err());
    Ok(())
}

#[test]
fn binary_is_reused_and_rebuilt_while_the_old_mapping_is_live() -> io::Result<()> {
    let dir = TestDirectory::new()?;
    let json = dir.0.join("catalog.json");
    let binary = dir.0.join("catalog.bin");
    let mut catalog = Catalog::builtin_seed();
    let (bundled, source) = CompiledCatalog::load_or_build_with_source(&dir.0)?;
    assert_eq!(source, CatalogSource::Bundled);
    assert_eq!(bundled.to_catalog(), catalog);
    write_current_json(&catalog, File::create(&json)?)?;
    let (first, source) = CompiledCatalog::load_or_build_with_source(&dir.0)?;
    assert_eq!(source, CatalogSource::Cache);
    let built_at = modified(&binary)?;
    assert_eq!(
        first.to_catalog(),
        CompiledCatalog::load_or_build(&dir.0)?.to_catalog()
    );
    assert_eq!(modified(&binary)?, built_at);
    catalog.items.clear();
    let changed = File::create(&json)?;
    write_current_json(&catalog, &changed)?;
    let newer = std::time::SystemTime::now() + std::time::Duration::from_secs(1);
    changed.set_modified(newer)?;
    drop(changed);
    let second = CompiledCatalog::load_or_build(&dir.0)?;
    catalog.refresh_builtin_pseudos();
    assert_eq!(second.to_catalog(), catalog);
    assert!(!first.to_catalog().items.is_empty());
    drop(second);
    let saved = first.save(&json)?;
    assert_eq!(saved.to_catalog(), first.to_catalog());
    assert_eq!(Catalog::read_json(File::open(&json)?)?, first.to_catalog());
    fs::remove_file(&json)?;
    assert_eq!(
        CompiledCatalog::load_or_build(&dir.0)?.to_catalog(),
        first.to_catalog()
    );
    Ok(())
}

#[test]
fn rebuilds_a_corrupt_cache_if_json_is_available() -> io::Result<()> {
    let dir = TestDirectory::new()?;
    let json = dir.0.join("catalog.json");
    let binary = dir.0.join("catalog.bin");
    fs::write(&binary, b"corrupt")?;
    assert!(CompiledCatalog::load_or_build(&dir.0).is_err());
    write_current_json(&Catalog::builtin_seed(), File::create(&json)?)?;
    assert_eq!(
        CompiledCatalog::load_or_build(&dir.0)?.to_catalog(),
        Catalog::builtin_seed()
    );
    Ok(())
}

fn write_current_json(catalog: &Catalog, writer: impl io::Write) -> io::Result<()> {
    serde_json::to_writer(
        writer,
        &CatalogCacheJson {
            import_revision: IMPORT_REVISION,
            catalog,
        },
    )?;
    Ok(())
}

#[test]
fn ignores_legacy_binary_and_json_with_obsolete_translations() -> io::Result<()> {
    let dir = TestDirectory::new()?;
    let json = dir.0.join("catalog.json");
    let binary = dir.0.join("catalog.bin");
    let seed = Catalog::builtin_seed();
    let mut legacy = seed.clone();
    legacy.items[0].name.ja = "誤対訳".into();
    legacy.write_json(File::create(&json)?)?;
    let mut encoded = encode(&legacy)?;
    encoded[4..8].copy_from_slice(&1_u32.to_le_bytes());
    fs::write(&binary, &encoded)?;
    let (loaded, source) = CompiledCatalog::load_or_build_with_source(&dir.0)?;
    assert_eq!(source, CatalogSource::Bundled);
    assert_eq!(loaded.to_catalog(), seed);
    assert_eq!(fs::read(&binary)?, encoded);
    assert_eq!(Catalog::read_json(File::open(&json)?)?, legacy);
    Ok(())
}
