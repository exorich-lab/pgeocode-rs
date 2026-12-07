# pgeocode-rs

[![CI](https://github.com/exorich-lab/pgeocode-rs/actions/workflows/main.yml/badge.svg)](https://github.com/exorich-lab/pgeocode-rs/actions/workflows/main.yml)
[![License: BSD-3-Clause](https://img.shields.io/badge/license-BSD--3--Clause-blue.svg)](LICENSE)

Pure-Rust library crate (`pgeocode`) for offline postal code geocoding and Haversine distance calculation across **125 countries**, backed by the [GeoNames](https://download.geonames.org/export/zip/) postal code database.

Rewritten from Python's [symerio/pgeocode](https://github.com/symerio/pgeocode) `0.5.0` with zero Python dependencies, compatible CSV caching, built-in fuzzy place-name search, and compact string-interned memory storage (`#![forbid(unsafe_code)]`).

## Installation

Add `pgeocode` to `Cargo.toml`:

```toml
[dependencies]
pgeocode = { git = "https://github.com/exorich-lab/pgeocode-rs", tag = "v0.5.0" }
```

Requires Rust 1.85+ (edition 2024).

## Quickstart

### Postal code lookup

```rust
use pgeocode::Nominatim;

fn main() -> pgeocode::Result<()> {
    // Downloads and caches FR on first call (~/.cache/pgeocode/FR.txt)
    let nomi = Nominatim::new("fr")?;

    // Single lookup returns Option<PostalRecordRef<'_>> (zero allocations)
    if let Some(paris) = nomi.query_postal_code("75013") {
        println!(
            "{:?}, {:?} ({:?}, {:?})",
            paris.place_name, paris.state_name, paris.latitude, paris.longitude
        );
    }

    // Batch lookup preserves input order; missing codes return PostalRecord::not_found
    let batch = nomi.query_postal_codes(&["75013", "69006", "99999"]);
    assert!(batch[0].is_found());
    assert!(!batch[2].is_found());
    Ok(())
}
```

### Place-name and fuzzy search

```rust
use pgeocode::{LocationQuery, Nominatim, SearchColumn};

fn main() -> pgeocode::Result<()> {
    let nomi = Nominatim::new("fr")?;

    // Case-insensitive regex/substring search on place_name (up to 100 rows)
    let exact = nomi.query_location("Strasbourg")?;

    // Search another column with custom limit
    let state = nomi.query_location_with(
        &LocationQuery::new("île")
            .column(SearchColumn::StateName)
            .top_k(10),
    )?;

    // Built-in fuzzy fallback (rapidfuzz ratio 0..=100, matches thefuzz.fuzz.ratio)
    let fuzzy = nomi.query_location_with(
        &LocationQuery::new("Straasborg")
            .fuzzy_threshold(80)
            .top_k(5),
    )?;

    println!("exact={}, state={}, fuzzy={}", exact.len(), state.len(), fuzzy.len());
    Ok(())
}
```

### Distance calculation

```rust
use pgeocode::{GeoDistance, haversine_distance, haversine_distances};

fn main() -> pgeocode::Result<()> {
    let dist = GeoDistance::new("fr")?;

    // Single pair (km); returns f64::NAN if either postal code is unknown
    let km = dist.query_postal_code("75013", "69006");
    println!("Paris -> Lyon: {km:.2} km");

    // Batch with 1-to-N / N-to-1 / N-to-N broadcasting
    let batch = dist.query_postal_codes(&["91120"], &["31000", "67000"])?;
    println!("distances: {batch:?}");

    // Direct coordinate calculation (decimal degrees -> km)
    let direct = haversine_distance(48.8322, 2.3561, 45.7679, 4.8506);
    let pairs = haversine_distances(
        &[(48.8322, 2.3561)],
        &[(45.7679, 4.8506), (48.5839, 7.7455)],
    )?;
    println!("direct={direct:.2}, pairs={pairs:?}");
    Ok(())
}
```

### Custom options and offline use

```rust
use pgeocode::{Nominatim, PostalRecord};

fn main() -> pgeocode::Result<()> {
    // Keep all rows per postal code and use a custom cache directory
    let de = Nominatim::builder("de")
        .unique(false)
        .data_dir("/tmp/pgeocode_data")
        .build()?;
    let places = de.query_postal_code_all("39167");
    println!("places for DE 39167: {}", places.len());

    // Build in memory without disk or network I/O
    let offline = Nominatim::from_records("fr", Vec::<PostalRecord>::new(), true)?;
    assert_eq!(offline.records().len(), 0);
    Ok(())
}
```

## Record fields

Both `PostalRecord` (owned, `Serialize`/`Deserialize`) and `PostalRecordRef<'a>` (borrowed, `Copy`, `Serialize`) expose all 12 GeoNames columns:

| Field | Type (`PostalRecordRef`) | Description |
| --- | --- | --- |
| `country_code` | `Option<&str>` | 2-letter ISO country code |
| `postal_code` | `&str` | Postal code (GB/IE/CA normalized to prefix token) |
| `place_name` | `Option<&str>` | Place name (comma-joined when `unique = true`) |
| `state_name` | `Option<&str>` | 1st-order subdivision name |
| `state_code` | `Option<&str>` | 1st-order subdivision code |
| `county_name` | `Option<&str>` | 2nd-order subdivision name |
| `county_code` | `Option<&str>` | 2nd-order subdivision code (`"NA"` preserved for Naples, IT) |
| `community_name` | `Option<&str>` | 3rd-order subdivision name |
| `community_code` | `Option<&str>` | 3rd-order subdivision code |
| `latitude` | `Option<f64>` | WGS84 latitude in decimal degrees |
| `longitude` | `Option<f64>` | WGS84 longitude in decimal degrees |
| `accuracy` | `Option<u8>` | Coordinate accuracy (1 = estimated, 6 = centroid) |

## Configuration

- **Cache directory**: `PGEOCODE_DATA_DIR`, defaulting to `~/.cache/pgeocode` (`%USERPROFILE%\.cache\pgeocode` on Windows). Stored as `{COUNTRY}.txt` and `{COUNTRY}-index.txt`, compatible with existing Python `pgeocode` caches.
- **Download mirrors**: Tries `https://download.geonames.org/export/zip/{country}.zip` first and falls back to `https://symerio.github.io/postal-codes-data/data/geonames/{country}.txt` on HTTP errors. Override with `Nominatim::builder(country).download_urls(...)`.

## Performance vs Python `pgeocode` 0.5.0

Measured on Apple Silicon with `/usr/bin/time -l` against Python 3.12 (`pgeocode 0.5.0`, `pandas 3.1.2`, `thefuzz 0.22.1`) on warm disk cache with identical checksums:

- **FR mixed workload** (load `Nominatim` + `GeoDistance`, 2 000 single lookups, 500 batch-7 lookups, 50 exact location queries, 20 fuzzy queries, 2 000 distance queries):
  - Wall time: `7.47 s` (Python) vs `0.27 s` (Rust) — **27.7x faster**
  - CPU instructions: `117.06 B` vs `1.78 B` — **65.8x fewer**
  - Peak RSS: `126.1 MiB` vs `20.7 MiB` — **6.1x less RAM**
- **5 countries loaded simultaneously** (`FR`, `US`, `DE`, `GB`, `IT` — 162 262 raw + 80 459 unique rows):
  - Peak RSS: `133.1 MiB` vs `25.4 MiB` — **5.2x less RAM**
  - CPU instructions: `3.05 B` vs `1.11 B` — **2.75x fewer**

## Supported countries (125)

All 125 two-letter ISO postal code datasets currently published on [GeoNames](https://download.geonames.org/export/zip/):

<details>
<summary>Show all 125 country codes</summary>

`AD`, `AE`, `AI`, `AL`, `AM`, `AR`, `AS`, `AT`, `AU`, `AX`, `AZ`, `BD`, `BE`, `BG`, `BM`, `BR`, `BY`, `CA`, `CC`, `CH`, `CL`, `CN`, `CO`, `CR`, `CX`, `CY`, `CZ`, `DE`, `DK`, `DO`, `DZ`, `EC`, `EE`, `ES`, `FI`, `FK`, `FM`, `FO`, `FR`, `GB`, `GF`, `GG`, `GI`, `GL`, `GP`, `GS`, `GT`, `GU`, `HK`, `HM`, `HN`, `HR`, `HT`, `HU`, `ID`, `IE`, `IM`, `IN`, `IO`, `IS`, `IT`, `JE`, `JP`, `KE`, `KR`, `LI`, `LK`, `LT`, `LU`, `LV`, `MA`, `MC`, `MD`, `MH`, `MK`, `MN`, `MO`, `MP`, `MQ`, `MT`, `MW`, `MX`, `MY`, `NC`, `NF`, `NL`, `NO`, `NR`, `NU`, `NZ`, `PA`, `PE`, `PF`, `PH`, `PK`, `PL`, `PM`, `PN`, `PR`, `PT`, `PW`, `PY`, `RE`, `RO`, `RS`, `RU`, `SE`, `SG`, `SI`, `SJ`, `SK`, `SM`, `TC`, `TH`, `TR`, `UA`, `US`, `UY`, `VA`, `VI`, `VN`, `WF`, `WS`, `YT`, `ZA`

</details>

## Development

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo test test_all_countries_download -- --ignored --nocapture
cargo doc --no-deps
cargo run --release --example bench
```

## License and Attribution

- Code: BSD 3-Clause License. See [LICENSE](LICENSE). Originally created in Python by [Symerio](https://github.com/symerio/pgeocode).
- Postal code data: [GeoNames](https://www.geonames.org/), licensed under [Creative Commons Attribution 4.0](https://creativecommons.org/licenses/by/4.0/).
