# AGENTS.md

Guidance for coding agents working in this repository.

## Overview

`pgeocode` is a pure-Rust library crate for offline postal code geocoding and Haversine distance calculation using GeoNames postal code datasets (125 countries).

## Commands

```bash
# Format check
cargo fmt --check

# Lint
cargo clippy --all-targets -- -D warnings

# Run tests (excludes slow all-125-countries network test)
cargo test

# Run slow test that downloads and verifies all 125 countries
cargo test test_all_countries_download -- --ignored --nocapture

# Build docs
cargo doc --no-deps

# Run release benchmark example
cargo run --release --example bench
```

## Architecture

- `src/lib.rs` — public crate exports
- `src/data.rs` — constants (`COUNTRIES_VALID`, `DATA_FIELDS`, `NA_VALUES`, `EARTH_RADIUS`, `DEFAULT_DOWNLOAD_URLS`), `PostalRecord`, `PostalRecordRef`, `RecordIter`, `SearchColumn`, compact interned `StringPool`/`CompactRow` storage, GeoNames download (`ureq` + `zip`), TSV/CSV parsing & caching, unique-index aggregation
- `src/nominatim.rs` — `Nominatim`, `NominatimBuilder`, `LocationQuery`, zero-overhead binary search on sorted unique index (and compact `Vec<u32>` index when `unique == false`), GB/IE/CA prefix normalization, regex + `rapidfuzz` fuzzy search
- `src/distance.rs` — `GeoDistance`, `GeoDistanceBuilder`, `haversine_distance`, `haversine_distances` with 1-to-N / N-to-1 broadcasting
- `src/error.rs` — `Error` and `Result<T>`

## Key Invariants

- `NA_VALUES` deliberately excludes `"NA"` because `"NA"` is Naples, Italy's `county_code`.
- `GB`, `IE`, and `CA` postal codes normalize to their first whitespace-delimited token (uppercased).
- `query_location` searches raw records even when `unique == true`, running case-insensitive regex search first and falling back to `rapidfuzz::fuzz::RatioBatchComparator` (`round_ties_even`, 0..100) when `fuzzy_threshold` is set.
- Cache directory is `PGEOCODE_DATA_DIR`, defaulting to `~/.cache/pgeocode` (`{COUNTRY}.txt` and `{COUNTRY}-index.txt`).

## Commit Guidelines

Do not add AI agent attribution (e.g., "Co-Authored-By") to commits.
