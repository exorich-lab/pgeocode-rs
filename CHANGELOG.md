# Changelog

## 0.5.0 (2026-12-08)

Pure-Rust rewrite of [symerio/pgeocode](https://github.com/symerio/pgeocode) `0.5.0`.

- Full `Nominatim`, `GeoDistance`, and `haversine_distance` / `haversine_distances` API in safe Rust (`#![forbid(unsafe_code)]`).
- Expanded supported countries from 95 to all 125 two-letter ISO postal code dumps currently published on GeoNames (`AE`, `AI`, `AL`, `AM`, `CC`, `CN`, `CX`, `EC`, `FK`, `GI`, `GS`, `HK`, `HM`, `HN`, `ID`, `IO`, `KE`, `MA`, `MN`, `MO`, `NF`, `NR`, `NU`, `PA`, `PF`, `PN`, `PY`, `TC`, `VN`, `WS` added).
- Compact string-interned in-memory store (`StringPool` + 56-byte `CompactRow`) with zero-allocation `PostalRecordRef` lookups and binary search over sorted unique postal codes.
- Built-in fuzzy place-name search via `rapidfuzz` (`RatioBatchComparator` with `round_ties_even`, matching `thefuzz.fuzz.ratio`).
- Compatible local CSV cache (`PGEOCODE_DATA_DIR` / `~/.cache/pgeocode`, `{COUNTRY}.txt` and `{COUNTRY}-index.txt`) and mirror fallback (`ureq` + `zip`).
- Preserves `"NA"` as a valid `county_code` (Naples, Italy) and GB/IE/CA prefix normalization.
