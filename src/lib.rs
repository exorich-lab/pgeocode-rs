//! High-performance offline postal code geocoding and great-circle distance calculation.
//!
//! Pure-Rust port of Python's [`pgeocode`](https://github.com/symerio/pgeocode), backed by
//! GeoNames postal code datasets for 125 countries.
//!
//! # Quickstart
//!
//! ```no_run
//! use pgeocode::{GeoDistance, LocationQuery, Nominatim};
//!
//! # fn main() -> pgeocode::Result<()> {
//! let nomi = Nominatim::new("fr")?;
//! let paris = nomi.query_postal_code("75013").expect("Paris 13");
//! println!("{:?} ({:?}, {:?})", paris.place_name, paris.latitude, paris.longitude);
//!
//! let fuzzy = nomi.query_location_with(&LocationQuery::new("Straasborg").fuzzy_threshold(80))?;
//! println!("fuzzy matches: {}", fuzzy.len());
//!
//! let dist = GeoDistance::new("fr")?;
//! println!("Paris -> Lyon: {:.2} km", dist.query_postal_code("75013", "69006"));
//! # Ok(())
//! # }
//! ```

#![forbid(unsafe_code)]

pub mod data;
pub mod distance;
pub mod error;
pub mod nominatim;

pub use data::{
    COUNTRIES_VALID, DATA_FIELDS, DEFAULT_DOWNLOAD_URLS, EARTH_RADIUS, NA_VALUES, PostalRecord,
    PostalRecordRef, RecordIter, SearchColumn, VERSION, build_unique_index, default_storage_dir,
    download_and_extract_url, download_country_data, is_valid_country, parse_csv, parse_tsv,
    write_csv,
};
pub use distance::{GeoDistance, GeoDistanceBuilder, haversine_distance, haversine_distances};
pub use error::{Error, Result};
pub use nominatim::{LocationQuery, Nominatim, NominatimBuilder};
