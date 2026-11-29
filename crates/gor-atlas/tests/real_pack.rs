//! Acceptance tests against the real bundled atlas pack
//! (`assets/atlas/ukraine-region`). Each test prints
//! "SKIPPED: real atlas pack not present yet" and passes when it is absent.

use gor_atlas::{AtlasPack, Bounds, DEFAULT_PACK_DIR, LonLat, SEA_RGBA, ShadeStyle};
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
            "oblasts_ukr" => pack.oblasts().expect("oblasts").features.len(),
            "roads_ukr" => pack.roads().expect("roads").features.len(),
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

#[test]
fn the_ukraine_detail_relief_is_finer_labelled_and_agrees_with_the_regional_one() {
    let Some((pack, _)) = real() else { return };
    let d = pack.relief_detail().expect("the bundled pack has a Ukraine detail relief");
    let spec = pack.manifest().relief_detail.as_ref().unwrap();
    assert_eq!((d.cols, d.rows, spec.cell_arcsec), (2220, 1032, 30));
    assert_eq!(spec.bounds, Bounds { west_deg: 22.0, east_deg: 40.5, south_deg: 44.0, north_deg: 52.6 });
    assert!(
        d.label().contains("resampled to 30\u{2033}") && d.label().contains("native 3\u{2033}") && d.label().ends_with("Ukraine detail"),
        "{}",
        d.label()
    );
    let kyiv = ll(30.52, 50.45);
    let fine = d.sample(kyiv);
    let coarse = pack.relief().sample(kyiv);
    assert!(fine.land && fine.source_present);
    let (f, c) = (fine.elevation_m.unwrap(), coarse.elevation_m.unwrap());
    assert!((80..=220).contains(&f) && (f - c).abs() < 60, "Kyiv detail {f} m, regional {c} m");
    // The detail grid is the one used inside Ukraine and the regional one outside its box.
    assert_eq!(pack.best_relief_at(kyiv).cols, 2220);
    assert_eq!(pack.best_relief_at(ll(15.0, 52.0)).cols, 1920);
    // Highest point of the Ukrainian Carpathians: the 30 arc-second cell is close to Hoverla (2061 m).
    let hoverla = d.sample(ll(24.50, 48.16)).elevation_m.unwrap();
    assert!((1700..=2100).contains(&hoverla), "Hoverla area {hoverla} m");
    // The Crimean mountains and the sea south of them.
    assert!(d.sample(ll(34.25, 44.61)).elevation_m.unwrap() > 1000);
    assert!(!d.sample(ll(35.0, 44.0)).land, "open Black Sea is not land");
    // Mean of the four detail cells inside a regional cell matches it to within rounding.
    let (cc, rr) = pack.relief().cell_of(kyiv).unwrap();
    let centre = pack.relief().cell_center(cc, rr);
    let q = 0.25 / 60.0;
    let mean: f64 = [(-q, q), (q, q), (-q, -q), (q, -q)]
        .iter()
        .map(|(dx, dy)| f64::from(d.sample(ll(centre.lon + dx, centre.lat + dy)).elevation_m.unwrap()))
        .sum::<f64>()
        / 4.0;
    assert!((mean - f64::from(pack.relief().elevation(cc, rr).unwrap())).abs() <= 1.0, "mean {mean}");
}

#[test]
fn oblasts_highways_and_ukraine_helpers() {
    let Some((pack, _)) = real() else { return };
    let oblasts = pack.oblasts().expect("oblasts");
    assert_eq!(oblasts.features.len(), 27);
    let iso = |p: LonLat| pack.oblast_at(p).and_then(|f| f.props.get("iso_3166_2").cloned()).unwrap_or_default();
    for (name, at, code) in [
        ("Simferopol", ll(34.10, 44.95), "UA-43"),
        ("Sevastopol", ll(33.52, 44.60), "UA-40"),
        ("Kyiv", ll(30.52, 50.45), "UA-30"),
        ("Lviv", ll(24.03, 49.84), "UA-46"),
        ("Kharkiv", ll(36.23, 49.99), "UA-63"),
        ("Odesa", ll(30.73, 46.48), "UA-51"),
    ] {
        assert_eq!(iso(at), code, "{name}");
    }
    // Every oblast says which country the source attributes it to; only Crimea and Sevastopol differ.
    let differ: Vec<&str> = oblasts
        .features
        .iter()
        .filter(|f| f.props.get("source_adm0_a3").map(String::as_str) != Some("UKR"))
        .map(|f| f.props["iso_3166_2"].as_str())
        .collect();
    assert_eq!(differ.len(), 2);
    assert!(differ.contains(&"UA-43") && differ.contains(&"UA-40"), "{differ:?}");
    assert!(pack.roads().expect("roads").features.len() >= 50);

    let b = pack.ukraine_bounds().expect("Ukraine bounds");
    assert!((22.0..22.3).contains(&b.west_deg) && (40.0..40.5).contains(&b.east_deg), "{b:?}");
    assert!((44.2..44.6).contains(&b.south_deg) && (52.2..52.6).contains(&b.north_deg), "{b:?}");
    assert!(pack.is_ukraine(pack.country_at("ukr", ll(30.52, 50.45)).unwrap()));
    assert!(!pack.is_ukraine(pack.country_at("ukr", ll(21.0, 52.2)).unwrap()), "Warsaw is a neighbour");
    let place = |n: &str| pack.places().features.iter().find(|p| p.name == n).unwrap();
    assert!(pack.place_is_ukraine("ukr", place("Simferopol")));
    assert!(!pack.place_is_ukraine("defacto", place("Simferopol")), "Crimea follows the variant");
    assert!(!pack.place_is_ukraine("ukr", place("Warsaw")));
}

#[test]
fn a_manifest_edit_that_mis_georeferences_the_detail_relief_is_refused() {
    let Some(copy) = copy_with_edited_manifest(|m| {
        m["relief_detail"]["bounds"]["west_deg"] = 23.0.into();
        m["relief_detail"]["bounds"]["east_deg"] = 41.5.into();
    }) else {
        return;
    };
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(
        matches!(&err, PackError::Invalid { detail, .. } if detail.contains("relief_detail") && detail.contains("mis-georeferenced")),
        "{err:?}"
    );
    // A pack without the detail keys (an old pack) still opens.
    let Some(copy) = copy_with_edited_manifest(|m| {
        m.as_object_mut().unwrap().remove("relief_detail");
    }) else {
        return;
    };
    let old = AtlasPack::open(copy.path());
    // The detail files are still listed in assets (so verified), the layers are still there.
    assert!(old.is_ok(), "{:?}", old.err());
    assert!(old.unwrap().relief_detail().is_none());
}

/// B1-2c: the overview's country layer contains all eight named countries.
/// The check runs for every boundary variant, and also requires each country
/// to have drawable geometry.
#[test]
fn b1_2c_overview_includes_the_eight_named_countries() {
    let Some((pack, _)) = real() else { return };
    let named = [
        ("UKR", "Ukraine"),
        ("POL", "Poland"),
        ("SVK", "Slovakia"),
        ("HUN", "Hungary"),
        ("ROU", "Romania"),
        ("MDA", "Moldova"),
        ("BLR", "Belarus"),
        ("RUS", "Russia"),
    ];
    for (variant, _) in pack.variants() {
        let layer = pack.countries(&variant).unwrap();
        for (id, name) in named {
            let f = layer.feature(id).unwrap_or_else(|| panic!("variant {variant}: country {id} ({name}) missing"));
            assert!(f.name.contains(name), "variant {variant}: {id} is named {:?}, expected it to contain {name:?}", f.name);
            assert!(!f.polygons.is_empty() && f.mesh.triangle_count() > 0, "variant {variant}: {name} has no geometry");
        }
    }
}
