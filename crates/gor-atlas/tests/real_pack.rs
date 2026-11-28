//! Acceptance tests against the real bundled atlas pack
//! (`assets/atlas/ukraine-region`). Each test prints
//! "SKIPPED: real atlas pack not present yet" and passes when it is absent.

use gor_atlas::{AtlasPack, DEFAULT_PACK_DIR, LonLat, SEA_RGBA, ShadeStyle};
use gor_core::canon::sha256_hex;
use gor_core::pack::{PackError, reinstall_remedy};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

fn pack_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join(DEFAULT_PACK_DIR)
}

/// The real pack, opened once for the whole test binary, with the time the
/// open took.
fn real() -> Option<&'static (AtlasPack, Duration)> {
    static PACK: OnceLock<Option<(AtlasPack, Duration)>> = OnceLock::new();
    let got = PACK.get_or_init(|| {
        let dir = pack_dir();
        if !dir.join("manifest.json").is_file() {
            return None;
        }
        let start = Instant::now();
        let pack = AtlasPack::open(&dir).unwrap_or_else(|e| panic!("the real atlas pack must open: {e}"));
        Some((pack, start.elapsed()))
    });
    if got.is_none() {
        println!("SKIPPED: real atlas pack not present yet ({})", pack_dir().display());
    }
    got.as_ref()
}

fn ll(lon: f64, lat: f64) -> LonLat {
    LonLat::new(lon, lat)
}

#[test]
fn opens_fully_verified_within_three_seconds() {
    let Some((pack, took)) = real() else { return };
    println!("real atlas pack opened and verified in {:.3} s ({})", took.as_secs_f64(), pack.root().display());
    assert!(*took < Duration::from_secs(3), "open took {took:?}");
    let m = pack.manifest();
    assert_eq!(m.pack_type, "atlas");
    assert_eq!(m.pack_id, "ukraine-region");
    for spec in &m.layers {
        let n = match spec.id.as_str() {
            "lakes" => pack.lakes().features.len(),
            "rivers" => pack.rivers().features.len(),
            "places" => pack.places().features.len(),
            _ => pack.countries(spec.variant.as_deref().unwrap()).unwrap().features.len(),
        };
        assert_eq!(n, spec.feature_count as usize, "{}", spec.id);
        assert!(n > 0, "{}", spec.id);
    }
    let (lo, hi) = pack.projection().bounds_km(m);
    assert!(lo[0] < hi[0] && lo[1] < hi[1]);
}

#[test]
fn boundary_variants_and_point_in_polygon() {
    let Some((pack, _)) = real() else { return };
    assert_eq!(pack.default_variant(), "ukr");
    let variants = pack.variants();
    assert_eq!(variants.iter().map(|(v, _)| v.as_str()).collect::<Vec<_>>(), ["defacto", "pol", "ukr"]);
    assert!(variants.iter().all(|(_, statement)| !statement.trim().is_empty()));

    let id = |v: &str, p: LonLat| pack.country_at(v, p).map(|f| f.id.clone()).unwrap_or_default();
    let simferopol = ll(34.10, 44.95);
    let mut report = Vec::new();
    for v in ["ukr", "pol", "defacto"] {
        let expected_crimea = if v == "defacto" { "RUS" } else { "UKR" };
        assert_eq!(id(v, simferopol), expected_crimea, "Simferopol under {v}");
        assert_eq!(id(v, ll(30.52, 50.45)), "UKR", "Kyiv under {v}");
        assert_eq!(id(v, ll(21.01, 52.23)), "POL", "Warsaw under {v}");
        assert_eq!(id(v, ll(28.86, 47.01)), "MDA", "Chisinau under {v}");
        assert_eq!(id(v, ll(27.56, 53.90)), "BLR", "Minsk under {v}");
        assert_eq!(id(v, ll(34.0, 43.5)), "", "open Black Sea under {v}");
        report.push(format!("{v}: Simferopol {}", id(v, simferopol)));
    }
    println!("point-in-polygon: {}", report.join("; "));
}

#[test]
fn places_use_the_variant_not_adm0name_and_capitals_are_national() {
    let Some((pack, _)) = real() else { return };
    let place = |name: &str| {
        pack.places().features.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("place {name} is listed"))
    };
    let simferopol = place("Simferopol");
    // The source's adm0name follows its de facto layer.
    assert_eq!(simferopol.props.get("adm0name").map(String::as_str), Some("Russia"));
    let country = |v: &str| pack.place_country(v, simferopol).map(|f| f.id.as_str());
    assert_eq!(country("ukr"), Some("UKR"));
    assert_eq!(country("pol"), Some("UKR"));
    assert_eq!(country("defacto"), Some("RUS"));

    let kyiv = place("Kyiv");
    assert!(kyiv.capital && !kyiv.regional_capital);
    assert_eq!(pack.place_country("ukr", kyiv).map(|f| f.id.as_str()), Some("UKR"));
    let kharkiv = place("Kharkiv");
    assert_eq!(kharkiv.props.get("capital").map(String::as_str), Some("1"));
    assert!(!kharkiv.capital && kharkiv.regional_capital);
    assert!(pack.places().features.iter().filter(|p| p.capital).all(|p| p.props["featurecla"] == "Admin-0 capital"));

    assert_eq!(pack.nearest_place(ll(30.50, 50.43), 30.0).map(|p| p.name.as_str()), Some("Kyiv"));
    assert!(pack.nearest_place(ll(34.0, 43.5), 5.0).is_none());
}

#[test]
fn every_outline_has_a_mesh_and_an_inside_label_anchor() {
    let Some((pack, _)) = real() else { return };
    for v in ["ukr", "pol", "defacto"] {
        for f in &pack.countries(v).unwrap().features {
            assert!(f.mesh.triangle_count() > 0, "{v} {}", f.id);
            assert!(f.contains(f.label_anchor), "{v} {} anchor {:?}", f.id, f.label_anchor);
        }
    }
    for f in &pack.lakes().features {
        assert!(f.contains(f.label_anchor), "lake {} anchor {:?}", f.id, f.label_anchor);
    }
    let ukr = pack.countries("ukr").unwrap().feature("UKR").unwrap();
    let a = ukr.label_anchor;
    assert!((22.0..40.0).contains(&a.lon) && (44.5..52.5).contains(&a.lat), "{a:?}");
}

#[test]
fn relief_matches_known_places_and_is_labelled() {
    let Some((pack, _)) = real() else { return };
    let r = pack.relief();
    assert!(r.label().contains("resampled to 60\u{2033}"), "{}", r.label());
    let kyiv = r.sample(ll(30.52, 50.45));
    let kyiv_m = kyiv.elevation_m.expect("Kyiv has an elevation");
    assert!((80..=220).contains(&kyiv_m), "Kyiv {kyiv_m} m");
    assert!(kyiv.land && kyiv.source_present);
    let black_sea = r.sample(ll(34.0, 43.5));
    assert_eq!(black_sea.elevation_m, None, "open Black Sea");
    assert!(!black_sea.land);
    // Sea of Azov: inside an existing tile, stored as 0 m, outside land.
    let azov = ll(36.5, 46.0);
    let s = r.sample(azov);
    assert!(s.source_present && !s.land, "{s:?}");

    let rgba = r.shaded_rgba(&ShadeStyle::default());
    assert_eq!(rgba.len(), r.cols as usize * r.rows as usize * 4);
    let px = |p: LonLat| -> [u8; 4] {
        let (c, row) = r.cell_of(p).unwrap();
        rgba[(row as usize * r.cols as usize + c as usize) * 4..][..4].try_into().unwrap()
    };
    assert_eq!(px(azov), SEA_RGBA, "Sea of Azov is drawn as water");
    assert_eq!(px(ll(34.0, 43.5)), SEA_RGBA, "Black Sea is drawn as water");
    assert_ne!(px(ll(30.52, 50.45)), SEA_RGBA, "Kyiv is drawn as land");
    println!("shaded relief sha256 {}", sha256_hex(&rgba));
}

#[test]
fn attribution_carries_the_required_credit_and_notice() {
    let Some((pack, _)) = real() else { return };
    let lines = pack.attribution_lines();
    let ne = pack.manifest().source("natural-earth").expect("Natural Earth source");
    let ne_credit = ne.credit.as_deref().expect("Natural Earth credit");
    assert!(ne_credit.contains("Natural Earth"));
    assert!(lines.iter().any(|l| l == ne_credit), "{lines:#?}");
    let dem = pack.manifest().source("copernicus-dem-glo90").expect("Copernicus source");
    let notice = dem.notice.as_deref().expect("Copernicus notice");
    assert!(notice.contains("Copernicus"));
    assert!(lines.iter().any(|l| l == notice), "{lines:#?}");
    assert!(lines.iter().any(|l| Some(l.as_str()) == dem.credit.as_deref()), "{lines:#?}");
    assert!(pack.attribution_text().is_some_and(|t| t.contains("Natural Earth")));
}

/// SHA-256 of every file in a flat directory.
fn snapshot(dir: &Path) -> BTreeMap<String, String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (e.file_name().to_string_lossy().into_owned(), sha256_hex(&std::fs::read(e.path()).unwrap()))
        })
        .collect()
}

#[test]
fn a_copy_missing_one_asset_names_it_and_the_installed_pack_is_untouched() {
    let dir = pack_dir();
    if !dir.join("manifest.json").is_file() {
        println!("SKIPPED: real atlas pack not present yet ({})", dir.display());
        return;
    }
    let before = snapshot(&dir);
    let copy = tempfile::tempdir().unwrap();
    for name in before.keys() {
        std::fs::copy(dir.join(name), copy.path().join(name)).unwrap();
    }
    std::fs::remove_file(copy.path().join("lakes.json")).unwrap();
    let err = AtlasPack::open(copy.path()).unwrap_err();
    match &err {
        PackError::MissingAsset { pack, asset, remedy } => {
            assert_eq!(asset, "lakes.json");
            assert_eq!(remedy, &reinstall_remedy(DEFAULT_PACK_DIR));
            assert_eq!(pack.pack_id, "ukraine-region");
        }
        other => panic!("expected MissingAsset, got {other:?}"),
    }
    println!("{err}");
    assert_eq!(snapshot(&dir), before, "the installed pack was not modified");
}

/// A temp copy of the real pack with `edit` applied to its parsed manifest (hashes untouched:
/// `manifest.json` itself is not covered by the content hash, which is the point of these tests).
fn copy_with_edited_manifest(edit: impl FnOnce(&mut serde_json::Value)) -> Option<tempfile::TempDir> {
    let dir = pack_dir();
    if !dir.join("manifest.json").is_file() {
        println!("SKIPPED: real atlas pack not present yet ({})", dir.display());
        return None;
    }
    let copy = tempfile::tempdir().unwrap();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), copy.path().join(entry.file_name())).unwrap();
    }
    let path = copy.path().join("manifest.json");
    let mut manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    edit(&mut manifest);
    std::fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    Some(copy)
}

#[test]
fn a_manifest_edit_that_mis_georeferences_the_relief_is_refused() {
    // Shift the whole grid one degree east: the 1920 x 840 grid at 60 arc-seconds still exactly
    // covers the (edited) bounds, so only the known-extent check can notice.
    let Some(copy) = copy_with_edited_manifest(|m| {
        m["bounds"]["west_deg"] = 14.into();
        m["bounds"]["east_deg"] = 46.into();
    }) else {
        return;
    };
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(
        matches!(&err, PackError::Invalid { detail, .. }
            if detail.contains("bounds") && detail.contains("ukraine-region") && detail.contains("mis-georeferenced")),
        "{err:?}"
    );
    assert_eq!(err.remedy(), reinstall_remedy(DEFAULT_PACK_DIR));

    // Each edge on its own, and a grid that no longer covers the bounds.
    for (edge, value) in [("west_deg", 12), ("east_deg", 44), ("south_deg", 44), ("north_deg", 58)] {
        let Some(copy) = copy_with_edited_manifest(|m| m["bounds"][edge] = value.into()) else { return };
        let err = AtlasPack::open(copy.path()).unwrap_err();
        assert!(matches!(&err, PackError::Invalid { detail, .. } if detail.contains("bounds")), "{edge}: {err:?}");
    }
    let Some(copy) = copy_with_edited_manifest(|m| m["relief"]["cell_arcsec"] = 30.into()) else { return };
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(matches!(&err, PackError::Invalid { detail, .. } if detail.contains("does not cover the bounds")), "{err:?}");

    // The unedited copy opens (the harness itself is sound).
    let Some(copy) = copy_with_edited_manifest(|_| {}) else { return };
    AtlasPack::open(copy.path()).unwrap();
}

#[test]
fn required_credit_and_notice_cannot_be_dropped_from_the_manifest() {
    let strip = |source: &'static str, keys: &'static [&'static str]| {
        copy_with_edited_manifest(move |m| {
            for s in m["sources"].as_array_mut().unwrap() {
                if s["id"] == source {
                    for k in keys {
                        s.as_object_mut().unwrap().remove(*k);
                    }
                }
            }
        })
    };
    // The reviewer's case: Copernicus credit and notice both removed.
    let Some(copy) = strip("copernicus-dem-glo90", &["credit", "notice"]) else { return };
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(
        matches!(&err, PackError::Invalid { detail, .. } if detail.contains("copernicus-dem-glo90") && detail.contains("credit")),
        "{err:?}"
    );
    // The notice alone.
    let Some(copy) = strip("copernicus-dem-glo90", &["notice"]) else { return };
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(
        matches!(&err, PackError::Invalid { detail, .. } if detail.contains("copernicus-dem-glo90") && detail.contains("notice")),
        "{err:?}"
    );
    // Natural Earth credit.
    let Some(copy) = strip("natural-earth", &["credit"]) else { return };
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(
        matches!(&err, PackError::Invalid { detail, .. } if detail.contains("natural-earth") && detail.contains("credit")),
        "{err:?}"
    );
    // A blank credit is no credit; a whole source dropped is refused too.
    let Some(copy) = copy_with_edited_manifest(|m| {
        for s in m["sources"].as_array_mut().unwrap() {
            if s["id"] == "natural-earth" {
                s["credit"] = "   ".into();
            }
        }
    }) else {
        return;
    };
    assert!(matches!(AtlasPack::open(copy.path()).unwrap_err(), PackError::Invalid { .. }));
    let Some(copy) =
        copy_with_edited_manifest(|m| m["sources"].as_array_mut().unwrap().retain(|s| s["id"] != "copernicus-dem-glo90"))
    else {
        return;
    };
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(matches!(&err, PackError::Invalid { detail, .. } if detail.contains("copernicus-dem-glo90")), "{err:?}");
}
