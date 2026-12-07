//! GeoNames constants, record model, compact interned storage, downloading, parsing, and caching.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Cursor, Read};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use crate::error::{Error, Result};

/// Library version (tracks upstream `pgeocode`).
pub const VERSION: &str = "0.5.0";

/// IUGG mean Earth radius in kilometers.
pub const EARTH_RADIUS: f64 = 6371.009;

/// Default download URL templates tried in order until one succeeds.
pub const DEFAULT_DOWNLOAD_URLS: &[&str] = &[
    "https://download.geonames.org/export/zip/{country}.zip",
    "https://symerio.github.io/postal-codes-data/data/geonames/{country}.txt",
];

/// Ordered GeoNames column names.
pub const DATA_FIELDS: [&str; 12] = [
    "country_code",
    "postal_code",
    "place_name",
    "state_name",
    "state_code",
    "county_name",
    "county_code",
    "community_name",
    "community_code",
    "latitude",
    "longitude",
    "accuracy",
];

/// Supported ISO 3166-1 alpha-2 country codes from GeoNames (125 countries, sorted).
pub const COUNTRIES_VALID: &[&str] = &[
    "AD", "AE", "AI", "AL", "AM", "AR", "AS", "AT", "AU", "AX", "AZ", "BD", "BE", "BG", "BM", "BR",
    "BY", "CA", "CC", "CH", "CL", "CN", "CO", "CR", "CX", "CY", "CZ", "DE", "DK", "DO", "DZ", "EC",
    "EE", "ES", "FI", "FK", "FM", "FO", "FR", "GB", "GF", "GG", "GI", "GL", "GP", "GS", "GT", "GU",
    "HK", "HM", "HN", "HR", "HT", "HU", "ID", "IE", "IM", "IN", "IO", "IS", "IT", "JE", "JP", "KE",
    "KR", "LI", "LK", "LT", "LU", "LV", "MA", "MC", "MD", "MH", "MK", "MN", "MO", "MP", "MQ", "MT",
    "MW", "MX", "MY", "NC", "NF", "NL", "NO", "NR", "NU", "NZ", "PA", "PE", "PF", "PH", "PK", "PL",
    "PM", "PN", "PR", "PT", "PW", "PY", "RE", "RO", "RS", "RU", "SE", "SG", "SI", "SJ", "SK", "SM",
    "TC", "TH", "TR", "UA", "US", "UY", "VA", "VI", "VN", "WF", "WS", "YT", "ZA",
];

/// Values treated as missing (`None` / `NaN`). Deliberately excludes `"NA"` (Naples, Italy).
pub const NA_VALUES: &[&str] = &[
    "", "#N/A", "#N/A N/A", "#NA", "-1.#IND", "-1.#QNAN", "-NaN", "-nan", "1.#IND", "1.#QNAN",
    "<NA>", "N/A", "NULL", "NaN", "n/a", "nan", "null",
];

const MAX_DOWNLOAD_BYTES: u64 = 128 * 1024 * 1024;
const NONE_SYM: u32 = u32::MAX;
const NONE_ACC: u8 = u8::MAX;

/// Returns `true` if `country` (case-insensitive) is in [`COUNTRIES_VALID`].
pub fn is_valid_country(country: &str) -> bool {
    let upper = country.to_ascii_uppercase();
    COUNTRIES_VALID.binary_search(&upper.as_str()).is_ok()
}

/// Default local cache directory: `PGEOCODE_DATA_DIR`, or `~/.cache/pgeocode`.
pub fn default_storage_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("PGEOCODE_DATA_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".cache").join("pgeocode")
}

/// An owned GeoNames postal code record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PostalRecord {
    /// Two-letter ISO country code.
    pub country_code: Option<String>,
    /// Postal code string.
    pub postal_code: String,
    /// Place name (city, town, or comma-joined list when indexed with `unique = true`).
    pub place_name: Option<String>,
    /// 1st-order administrative subdivision name (state / region).
    pub state_name: Option<String>,
    /// 1st-order administrative subdivision code.
    pub state_code: Option<String>,
    /// 2nd-order administrative subdivision name (county / province).
    pub county_name: Option<String>,
    /// 2nd-order administrative subdivision code (note: `"NA"` is valid for Naples, Italy).
    pub county_code: Option<String>,
    /// 3rd-order administrative subdivision name (community).
    pub community_name: Option<String>,
    /// 3rd-order administrative subdivision code.
    pub community_code: Option<String>,
    /// Estimated WGS84 latitude in decimal degrees.
    pub latitude: Option<f64>,
    /// Estimated WGS84 longitude in decimal degrees.
    pub longitude: Option<f64>,
    /// Coordinate accuracy from 1 (estimated) to 6 (centroid).
    pub accuracy: Option<u8>,
}

impl PostalRecord {
    /// Creates an empty placeholder record for a postal code that was not found.
    pub fn not_found(postal_code: impl Into<String>) -> Self {
        Self {
            country_code: None,
            postal_code: postal_code.into(),
            place_name: None,
            state_name: None,
            state_code: None,
            county_name: None,
            county_code: None,
            community_name: None,
            community_code: None,
            latitude: None,
            longitude: None,
            accuracy: None,
        }
    }

    /// Returns `true` if this record came from the dataset rather than [`PostalRecord::not_found`].
    pub fn is_found(&self) -> bool {
        self.country_code.is_some()
            || self.place_name.is_some()
            || self.latitude.is_some()
            || self.longitude.is_some()
    }

    /// Returns the string value of `col`, if present.
    pub fn column_str(&self, col: SearchColumn) -> Option<Cow<'_, str>> {
        match col {
            SearchColumn::CountryCode => self.country_code.as_deref().map(Cow::Borrowed),
            SearchColumn::PostalCode => Some(Cow::Borrowed(self.postal_code.as_str())),
            SearchColumn::PlaceName => self.place_name.as_deref().map(Cow::Borrowed),
            SearchColumn::StateName => self.state_name.as_deref().map(Cow::Borrowed),
            SearchColumn::StateCode => self.state_code.as_deref().map(Cow::Borrowed),
            SearchColumn::CountyName => self.county_name.as_deref().map(Cow::Borrowed),
            SearchColumn::CountyCode => self.county_code.as_deref().map(Cow::Borrowed),
            SearchColumn::CommunityName => self.community_name.as_deref().map(Cow::Borrowed),
            SearchColumn::CommunityCode => self.community_code.as_deref().map(Cow::Borrowed),
            SearchColumn::Latitude => self.latitude.map(|v| Cow::Owned(v.to_string())),
            SearchColumn::Longitude => self.longitude.map(|v| Cow::Owned(v.to_string())),
            SearchColumn::Accuracy => self.accuracy.map(|v| Cow::Owned(v.to_string())),
        }
    }
}

/// Zero-allocation borrowed view of a GeoNames postal code record stored inside [`crate::Nominatim`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PostalRecordRef<'a> {
    /// Two-letter ISO country code.
    pub country_code: Option<&'a str>,
    /// Postal code string.
    pub postal_code: &'a str,
    /// Place name (city, town, or comma-joined list when indexed with `unique = true`).
    pub place_name: Option<&'a str>,
    /// 1st-order administrative subdivision name (state / region).
    pub state_name: Option<&'a str>,
    /// 1st-order administrative subdivision code.
    pub state_code: Option<&'a str>,
    /// 2nd-order administrative subdivision name (county / province).
    pub county_name: Option<&'a str>,
    /// 2nd-order administrative subdivision code (note: `"NA"` is valid for Naples, Italy).
    pub county_code: Option<&'a str>,
    /// 3rd-order administrative subdivision name (community).
    pub community_name: Option<&'a str>,
    /// 3rd-order administrative subdivision code.
    pub community_code: Option<&'a str>,
    /// Estimated WGS84 latitude in decimal degrees.
    pub latitude: Option<f64>,
    /// Estimated WGS84 longitude in decimal degrees.
    pub longitude: Option<f64>,
    /// Coordinate accuracy from 1 (estimated) to 6 (centroid).
    pub accuracy: Option<u8>,
}

impl PostalRecordRef<'_> {
    /// Returns `true` if this record has dataset values.
    pub fn is_found(&self) -> bool {
        self.country_code.is_some()
            || self.place_name.is_some()
            || self.latitude.is_some()
            || self.longitude.is_some()
    }

    /// Converts this borrowed view into an owned [`PostalRecord`].
    pub fn to_owned_record(self) -> PostalRecord {
        PostalRecord {
            country_code: self.country_code.map(str::to_string),
            postal_code: self.postal_code.to_string(),
            place_name: self.place_name.map(str::to_string),
            state_name: self.state_name.map(str::to_string),
            state_code: self.state_code.map(str::to_string),
            county_name: self.county_name.map(str::to_string),
            county_code: self.county_code.map(str::to_string),
            community_name: self.community_name.map(str::to_string),
            community_code: self.community_code.map(str::to_string),
            latitude: self.latitude,
            longitude: self.longitude,
            accuracy: self.accuracy,
        }
    }
}

impl From<PostalRecordRef<'_>> for PostalRecord {
    fn from(value: PostalRecordRef<'_>) -> Self {
        value.to_owned_record()
    }
}

/// Column selector for [`crate::Nominatim::query_location_with`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SearchColumn {
    CountryCode,
    PostalCode,
    PlaceName,
    StateName,
    StateCode,
    CountyName,
    CountyCode,
    CommunityName,
    CommunityCode,
    Latitude,
    Longitude,
    Accuracy,
}

impl SearchColumn {
    /// Column name as in [`DATA_FIELDS`].
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CountryCode => "country_code",
            Self::PostalCode => "postal_code",
            Self::PlaceName => "place_name",
            Self::StateName => "state_name",
            Self::StateCode => "state_code",
            Self::CountyName => "county_name",
            Self::CountyCode => "county_code",
            Self::CommunityName => "community_name",
            Self::CommunityCode => "community_code",
            Self::Latitude => "latitude",
            Self::Longitude => "longitude",
            Self::Accuracy => "accuracy",
        }
    }
}

impl FromStr for SearchColumn {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "country_code" => Ok(Self::CountryCode),
            "postal_code" => Ok(Self::PostalCode),
            "place_name" => Ok(Self::PlaceName),
            "state_name" => Ok(Self::StateName),
            "state_code" => Ok(Self::StateCode),
            "county_name" => Ok(Self::CountyName),
            "county_code" => Ok(Self::CountyCode),
            "community_name" => Ok(Self::CommunityName),
            "community_code" => Ok(Self::CommunityCode),
            "latitude" => Ok(Self::Latitude),
            "longitude" => Ok(Self::Longitude),
            "accuracy" => Ok(Self::Accuracy),
            other => Err(Error::InvalidColumn(other.to_string())),
        }
    }
}

/// Contiguous interned string arena: every unique string is stored once in `arena`,
/// indexed by `u32` symbol IDs via `offsets` (4 bytes per unique string, zero per-string mallocs).
#[derive(Debug, Clone)]
pub(crate) struct StringPool {
    arena: String,
    offsets: Vec<u32>,
}

impl StringPool {
    #[inline]
    pub(crate) fn get(&self, sym: u32) -> Option<&str> {
        if sym == NONE_SYM {
            return None;
        }
        let idx = sym as usize;
        let start = self.offsets[idx] as usize;
        let end = self.offsets[idx + 1] as usize;
        Some(&self.arena[start..end])
    }

    #[inline]
    pub(crate) fn get_or_empty(&self, sym: u32) -> &str {
        self.get(sym).unwrap_or("")
    }
}

pub(crate) struct StringPoolBuilder {
    arena: String,
    offsets: Vec<u32>,
    dedup: HashMap<String, u32>,
}

impl StringPoolBuilder {
    pub(crate) fn new() -> Self {
        Self {
            arena: String::new(),
            offsets: vec![0],
            dedup: HashMap::new(),
        }
    }

    pub(crate) fn intern(&mut self, s: &str) -> u32 {
        if let Some(&id) = self.dedup.get(s) {
            return id;
        }
        let id = (self.offsets.len() - 1) as u32;
        self.arena.push_str(s);
        self.offsets.push(self.arena.len() as u32);
        self.dedup.insert(s.to_string(), id);
        id
    }

    pub(crate) fn intern_opt(&mut self, s: Option<&str>) -> u32 {
        match s {
            Some(v) if !is_na(v) => self.intern(v),
            _ => NONE_SYM,
        }
    }

    pub(crate) fn push_raw(&mut self, s: &str) -> u32 {
        let id = (self.offsets.len() - 1) as u32;
        self.arena.push_str(s);
        self.offsets.push(self.arena.len() as u32);
        id
    }

    pub(crate) fn push_raw_opt(&mut self, s: Option<&str>) -> u32 {
        match s {
            Some(v) if !is_na(v) => self.push_raw(v),
            _ => NONE_SYM,
        }
    }

    pub(crate) fn push_postal(&mut self, s: Option<&str>) -> u32 {
        match s {
            Some(v) if !is_na(v) => self.push_raw(v),
            _ => self.intern(""),
        }
    }

    pub(crate) fn get(&self, sym: u32) -> Option<&str> {
        if sym == NONE_SYM {
            return None;
        }
        let idx = sym as usize;
        let start = self.offsets[idx] as usize;
        let end = self.offsets[idx + 1] as usize;
        Some(&self.arena[start..end])
    }

    pub(crate) fn finish(mut self) -> StringPool {
        drop(self.dedup);
        self.arena.shrink_to_fit();
        self.offsets.shrink_to_fit();
        StringPool {
            arena: self.arena,
            offsets: self.offsets,
        }
    }
}

/// 56-byte cache-friendly row using interned `u32` string IDs, `f64::NAN` for missing coords,
/// and `u8::MAX` for missing accuracy.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CompactRow {
    pub(crate) latitude: f64,
    pub(crate) longitude: f64,
    pub(crate) country_code: u32,
    pub(crate) postal_code: u32,
    pub(crate) place_name: u32,
    pub(crate) state_name: u32,
    pub(crate) state_code: u32,
    pub(crate) county_name: u32,
    pub(crate) county_code: u32,
    pub(crate) community_name: u32,
    pub(crate) community_code: u32,
    pub(crate) accuracy: u8,
}

impl CompactRow {
    #[inline]
    pub(crate) fn as_ref<'a>(&self, pool: &'a StringPool) -> PostalRecordRef<'a> {
        PostalRecordRef {
            country_code: pool.get(self.country_code),
            postal_code: pool.get_or_empty(self.postal_code),
            place_name: pool.get(self.place_name),
            state_name: pool.get(self.state_name),
            state_code: pool.get(self.state_code),
            county_name: pool.get(self.county_name),
            county_code: pool.get(self.county_code),
            community_name: pool.get(self.community_name),
            community_code: pool.get(self.community_code),
            latitude: self.latitude.is_finite().then_some(self.latitude),
            longitude: self.longitude.is_finite().then_some(self.longitude),
            accuracy: (self.accuracy != NONE_ACC).then_some(self.accuracy),
        }
    }

    #[inline]
    pub(crate) fn column_str<'a>(
        &self,
        pool: &'a StringPool,
        col: SearchColumn,
    ) -> Option<Cow<'a, str>> {
        match col {
            SearchColumn::CountryCode => pool.get(self.country_code).map(Cow::Borrowed),
            SearchColumn::PostalCode => Some(Cow::Borrowed(pool.get_or_empty(self.postal_code))),
            SearchColumn::PlaceName => pool.get(self.place_name).map(Cow::Borrowed),
            SearchColumn::StateName => pool.get(self.state_name).map(Cow::Borrowed),
            SearchColumn::StateCode => pool.get(self.state_code).map(Cow::Borrowed),
            SearchColumn::CountyName => pool.get(self.county_name).map(Cow::Borrowed),
            SearchColumn::CountyCode => pool.get(self.county_code).map(Cow::Borrowed),
            SearchColumn::CommunityName => pool.get(self.community_name).map(Cow::Borrowed),
            SearchColumn::CommunityCode => pool.get(self.community_code).map(Cow::Borrowed),
            SearchColumn::Latitude => self
                .latitude
                .is_finite()
                .then(|| Cow::Owned(self.latitude.to_string())),
            SearchColumn::Longitude => self
                .longitude
                .is_finite()
                .then(|| Cow::Owned(self.longitude.to_string())),
            SearchColumn::Accuracy => {
                (self.accuracy != NONE_ACC).then(|| Cow::Owned(self.accuracy.to_string()))
            }
        }
    }
}

/// Iterator over [`PostalRecordRef`] entries inside a [`crate::Nominatim`] dataset.
#[derive(Debug, Clone)]
pub struct RecordIter<'a> {
    pool: &'a StringPool,
    rows: std::slice::Iter<'a, CompactRow>,
}

impl<'a> RecordIter<'a> {
    pub(crate) fn new(pool: &'a StringPool, rows: &'a [CompactRow]) -> Self {
        Self {
            pool,
            rows: rows.iter(),
        }
    }
}

impl<'a> Iterator for RecordIter<'a> {
    type Item = PostalRecordRef<'a>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.rows.next().map(|row| row.as_ref(self.pool))
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.rows.size_hint()
    }
}

impl ExactSizeIterator for RecordIter<'_> {
    #[inline]
    fn len(&self) -> usize {
        self.rows.len()
    }
}

impl DoubleEndedIterator for RecordIter<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        self.rows.next_back().map(|row| row.as_ref(self.pool))
    }
}

fn is_na(s: &str) -> bool {
    NA_VALUES.contains(&s)
}

fn opt_str(field: Option<&str>) -> Option<String> {
    match field {
        Some(s) if !is_na(s) => Some(s.to_string()),
        _ => None,
    }
}

fn opt_f64(field: Option<&str>) -> Option<f64> {
    let s = field?;
    if is_na(s) {
        return None;
    }
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn opt_u8(field: Option<&str>) -> Option<u8> {
    let s = field?;
    if is_na(s) {
        return None;
    }
    if let Ok(v) = s.parse::<u8>() {
        return Some(v);
    }
    // Python pandas writes accuracy as float (e.g. "4.0") when any row in the file lacks it.
    let f = s.parse::<f64>().ok()?;
    if f.is_finite() && (0.0..=255.0).contains(&f) && f.fract() == 0.0 {
        Some(f as u8)
    } else {
        None
    }
}

fn parse_record_fields(rec: &csv::StringRecord) -> PostalRecord {
    PostalRecord {
        country_code: opt_str(rec.get(0)),
        postal_code: opt_str(rec.get(1)).unwrap_or_default(),
        place_name: opt_str(rec.get(2)),
        state_name: opt_str(rec.get(3)),
        state_code: opt_str(rec.get(4)),
        county_name: opt_str(rec.get(5)),
        county_code: opt_str(rec.get(6)),
        community_name: opt_str(rec.get(7)),
        community_code: opt_str(rec.get(8)),
        latitude: opt_f64(rec.get(9)),
        longitude: opt_f64(rec.get(10)),
        accuracy: opt_u8(rec.get(11)),
    }
}

fn parse_compact_fields(rec: &csv::StringRecord, pool: &mut StringPoolBuilder) -> CompactRow {
    CompactRow {
        latitude: opt_f64(rec.get(9)).unwrap_or(f64::NAN),
        longitude: opt_f64(rec.get(10)).unwrap_or(f64::NAN),
        country_code: pool.intern_opt(rec.get(0)),
        postal_code: pool.push_postal(rec.get(1)),
        place_name: pool.push_raw_opt(rec.get(2)),
        state_name: pool.intern_opt(rec.get(3)),
        state_code: pool.intern_opt(rec.get(4)),
        county_name: pool.intern_opt(rec.get(5)),
        county_code: pool.intern_opt(rec.get(6)),
        community_name: pool.intern_opt(rec.get(7)),
        community_code: pool.intern_opt(rec.get(8)),
        accuracy: opt_u8(rec.get(11)).unwrap_or(NONE_ACC),
    }
}

pub(crate) fn parse_tsv_compact<R: Read>(
    reader: R,
    pool: &mut StringPoolBuilder,
) -> Result<Vec<CompactRow>> {
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(b'\t')
        .has_headers(false)
        .flexible(true)
        .from_reader(reader);

    let mut rows = Vec::new();
    let mut rec = csv::StringRecord::new();
    while rdr.read_record(&mut rec)? {
        rows.push(parse_compact_fields(&rec, pool));
    }
    rows.shrink_to_fit();
    Ok(rows)
}

pub(crate) fn parse_csv_compact<R: Read>(
    reader: R,
    pool: &mut StringPoolBuilder,
) -> Result<Vec<CompactRow>> {
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(b',')
        .has_headers(true)
        .flexible(true)
        .from_reader(reader);

    let mut rows = Vec::new();
    let mut rec = csv::StringRecord::new();
    while rdr.read_record(&mut rec)? {
        rows.push(parse_compact_fields(&rec, pool));
    }
    rows.shrink_to_fit();
    Ok(rows)
}

pub(crate) fn write_compact_csv(
    path: &Path,
    rows: &[CompactRow],
    pool: &StringPoolBuilder,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = File::create(path)?;
    let mut wtr = csv::Writer::from_writer(BufWriter::new(file));
    wtr.write_record(DATA_FIELDS)?;

    for row in rows {
        let lat = if row.latitude.is_finite() {
            row.latitude.to_string()
        } else {
            String::new()
        };
        let lon = if row.longitude.is_finite() {
            row.longitude.to_string()
        } else {
            String::new()
        };
        let acc = if row.accuracy != NONE_ACC {
            row.accuracy.to_string()
        } else {
            String::new()
        };
        wtr.write_record([
            pool.get(row.country_code).unwrap_or(""),
            pool.get(row.postal_code).unwrap_or(""),
            pool.get(row.place_name).unwrap_or(""),
            pool.get(row.state_name).unwrap_or(""),
            pool.get(row.state_code).unwrap_or(""),
            pool.get(row.county_name).unwrap_or(""),
            pool.get(row.county_code).unwrap_or(""),
            pool.get(row.community_name).unwrap_or(""),
            pool.get(row.community_code).unwrap_or(""),
            lat.as_str(),
            lon.as_str(),
            acc.as_str(),
        ])?;
    }
    wtr.flush()?;
    Ok(())
}

pub(crate) fn build_unique_index_compact(
    raw_rows: &[CompactRow],
    pool: &mut StringPoolBuilder,
) -> Vec<CompactRow> {
    struct Acc {
        country_code: u32,
        place_names: Vec<u32>,
        state_name: u32,
        state_code: u32,
        county_name: u32,
        county_code: u32,
        community_name: u32,
        community_code: u32,
        lat_sum: f64,
        lat_count: usize,
        lon_sum: f64,
        lon_count: usize,
        accuracy: u8,
    }

    // Group rows by postal_code text (sorted ascending by BTreeMap), preserving symbol IDs.
    let mut groups: BTreeMap<String, (u32, Acc)> = BTreeMap::new();
    for row in raw_rows {
        let pc = pool.get(row.postal_code).unwrap_or("");
        if pc.is_empty() {
            continue;
        }
        let (_, entry) = groups.entry(pc.to_string()).or_insert_with(|| {
            (
                row.postal_code,
                Acc {
                    country_code: NONE_SYM,
                    place_names: Vec::new(),
                    state_name: NONE_SYM,
                    state_code: NONE_SYM,
                    county_name: NONE_SYM,
                    county_code: NONE_SYM,
                    community_name: NONE_SYM,
                    community_code: NONE_SYM,
                    lat_sum: 0.0,
                    lat_count: 0,
                    lon_sum: 0.0,
                    lon_count: 0,
                    accuracy: NONE_ACC,
                },
            )
        });

        if entry.country_code == NONE_SYM {
            entry.country_code = row.country_code;
        }
        entry.place_names.push(row.place_name);
        if entry.state_name == NONE_SYM {
            entry.state_name = row.state_name;
        }
        if entry.state_code == NONE_SYM {
            entry.state_code = row.state_code;
        }
        if entry.county_name == NONE_SYM {
            entry.county_name = row.county_name;
        }
        if entry.county_code == NONE_SYM {
            entry.county_code = row.county_code;
        }
        if entry.community_name == NONE_SYM {
            entry.community_name = row.community_name;
        }
        if entry.community_code == NONE_SYM {
            entry.community_code = row.community_code;
        }
        if row.latitude.is_finite() {
            entry.lat_sum += row.latitude;
            entry.lat_count += 1;
        }
        if row.longitude.is_finite() {
            entry.lon_sum += row.longitude;
            entry.lon_count += 1;
        }
        if entry.accuracy == NONE_ACC {
            entry.accuracy = row.accuracy;
        }
    }

    let mut joined = String::new();
    let mut out = Vec::with_capacity(groups.len());
    for (_, (postal_code, acc)) in groups {
        let place_sym = if acc.place_names.len() == 1 && acc.place_names[0] != NONE_SYM {
            acc.place_names[0]
        } else {
            joined.clear();
            for (i, &sym) in acc.place_names.iter().enumerate() {
                if i > 0 {
                    joined.push_str(", ");
                }
                joined.push_str(pool.get(sym).unwrap_or("nan"));
            }
            pool.push_raw(&joined)
        };

        out.push(CompactRow {
            latitude: if acc.lat_count > 0 {
                acc.lat_sum / acc.lat_count as f64
            } else {
                f64::NAN
            },
            longitude: if acc.lon_count > 0 {
                acc.lon_sum / acc.lon_count as f64
            } else {
                f64::NAN
            },
            country_code: acc.country_code,
            postal_code,
            place_name: place_sym,
            state_name: acc.state_name,
            state_code: acc.state_code,
            county_name: acc.county_name,
            county_code: acc.county_code,
            community_name: acc.community_name,
            community_code: acc.community_code,
            accuracy: acc.accuracy,
        });
    }
    out.shrink_to_fit();
    out
}

pub(crate) fn intern_owned_records(
    records: &[PostalRecord],
    pool: &mut StringPoolBuilder,
) -> Vec<CompactRow> {
    let mut out = Vec::with_capacity(records.len());
    for rec in records {
        out.push(CompactRow {
            latitude: rec.latitude.filter(|v| v.is_finite()).unwrap_or(f64::NAN),
            longitude: rec.longitude.filter(|v| v.is_finite()).unwrap_or(f64::NAN),
            country_code: pool.intern_opt(rec.country_code.as_deref()),
            postal_code: pool.push_raw(&rec.postal_code),
            place_name: pool.push_raw_opt(rec.place_name.as_deref()),
            state_name: pool.intern_opt(rec.state_name.as_deref()),
            state_code: pool.intern_opt(rec.state_code.as_deref()),
            county_name: pool.intern_opt(rec.county_name.as_deref()),
            county_code: pool.intern_opt(rec.county_code.as_deref()),
            community_name: pool.intern_opt(rec.community_name.as_deref()),
            community_code: pool.intern_opt(rec.community_code.as_deref()),
            accuracy: rec.accuracy.unwrap_or(NONE_ACC),
        });
    }
    out
}

/// Parses a headerless GeoNames tab-separated file.
pub fn parse_tsv<R: Read>(reader: R) -> Result<Vec<PostalRecord>> {
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(b'\t')
        .has_headers(false)
        .flexible(true)
        .from_reader(reader);

    let mut records = Vec::new();
    let mut row = csv::StringRecord::new();
    while rdr.read_record(&mut row)? {
        records.push(parse_record_fields(&row));
    }
    Ok(records)
}

/// Parses a cached comma-separated `{COUNTRY}.txt` or `{COUNTRY}-index.txt` file with header row.
pub fn parse_csv<R: Read>(reader: R) -> Result<Vec<PostalRecord>> {
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(b',')
        .has_headers(true)
        .flexible(true)
        .from_reader(reader);

    let mut records = Vec::new();
    let mut row = csv::StringRecord::new();
    while rdr.read_record(&mut row)? {
        records.push(parse_record_fields(&row));
    }
    Ok(records)
}

/// Writes records to a CSV file compatible with Python `pgeocode` cache files.
pub fn write_csv(path: &Path, records: &[PostalRecord]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = File::create(path)?;
    let mut wtr = csv::Writer::from_writer(BufWriter::new(file));
    wtr.write_record(DATA_FIELDS)?;

    for rec in records {
        let lat = rec.latitude.map(|v| v.to_string()).unwrap_or_default();
        let lon = rec.longitude.map(|v| v.to_string()).unwrap_or_default();
        let acc = rec.accuracy.map(|v| v.to_string()).unwrap_or_default();
        wtr.write_record([
            rec.country_code.as_deref().unwrap_or(""),
            rec.postal_code.as_str(),
            rec.place_name.as_deref().unwrap_or(""),
            rec.state_name.as_deref().unwrap_or(""),
            rec.state_code.as_deref().unwrap_or(""),
            rec.county_name.as_deref().unwrap_or(""),
            rec.county_code.as_deref().unwrap_or(""),
            rec.community_name.as_deref().unwrap_or(""),
            rec.community_code.as_deref().unwrap_or(""),
            lat.as_str(),
            lon.as_str(),
            acc.as_str(),
        ])?;
    }
    wtr.flush()?;
    Ok(())
}

/// Builds a unique postal-code index matching `pgeocode.Nominatim._index_postal_codes`:
/// groups by `postal_code` (sorted ascending, dropping empty postal codes), averages
/// finite `latitude`/`longitude`, joins `place_name` with `", "`, and keeps the first
/// non-null value for every other column.
pub fn build_unique_index(records: &[PostalRecord]) -> Vec<PostalRecord> {
    struct Acc<'a> {
        country_code: Option<&'a str>,
        place_names: Vec<&'a str>,
        state_name: Option<&'a str>,
        state_code: Option<&'a str>,
        county_name: Option<&'a str>,
        county_code: Option<&'a str>,
        community_name: Option<&'a str>,
        community_code: Option<&'a str>,
        lat_sum: f64,
        lat_count: usize,
        lon_sum: f64,
        lon_count: usize,
        accuracy: Option<u8>,
    }

    let mut groups: BTreeMap<&str, Acc<'_>> = BTreeMap::new();

    for rec in records {
        if rec.postal_code.is_empty() {
            continue;
        }
        let entry = groups
            .entry(rec.postal_code.as_str())
            .or_insert_with(|| Acc {
                country_code: None,
                place_names: Vec::new(),
                state_name: None,
                state_code: None,
                county_name: None,
                county_code: None,
                community_name: None,
                community_code: None,
                lat_sum: 0.0,
                lat_count: 0,
                lon_sum: 0.0,
                lon_count: 0,
                accuracy: None,
            });

        if entry.country_code.is_none() {
            entry.country_code = rec.country_code.as_deref();
        }
        entry
            .place_names
            .push(rec.place_name.as_deref().unwrap_or("nan"));
        if entry.state_name.is_none() {
            entry.state_name = rec.state_name.as_deref();
        }
        if entry.state_code.is_none() {
            entry.state_code = rec.state_code.as_deref();
        }
        if entry.county_name.is_none() {
            entry.county_name = rec.county_name.as_deref();
        }
        if entry.county_code.is_none() {
            entry.county_code = rec.county_code.as_deref();
        }
        if entry.community_name.is_none() {
            entry.community_name = rec.community_name.as_deref();
        }
        if entry.community_code.is_none() {
            entry.community_code = rec.community_code.as_deref();
        }
        if let Some(lat) = rec.latitude
            && lat.is_finite()
        {
            entry.lat_sum += lat;
            entry.lat_count += 1;
        }
        if let Some(lon) = rec.longitude
            && lon.is_finite()
        {
            entry.lon_sum += lon;
            entry.lon_count += 1;
        }
        if entry.accuracy.is_none() {
            entry.accuracy = rec.accuracy;
        }
    }

    groups
        .into_iter()
        .map(|(postal_code, acc)| PostalRecord {
            country_code: acc.country_code.map(str::to_string),
            postal_code: postal_code.to_string(),
            place_name: Some(acc.place_names.join(", ")),
            state_name: acc.state_name.map(str::to_string),
            state_code: acc.state_code.map(str::to_string),
            county_name: acc.county_name.map(str::to_string),
            county_code: acc.county_code.map(str::to_string),
            community_name: acc.community_name.map(str::to_string),
            community_code: acc.community_code.map(str::to_string),
            latitude: (acc.lat_count > 0).then_some(acc.lat_sum / acc.lat_count as f64),
            longitude: (acc.lon_count > 0).then_some(acc.lon_sum / acc.lon_count as f64),
            accuracy: acc.accuracy,
        })
        .collect()
}

/// Downloads a single URL and, if it ends with `.zip`, extracts `{COUNTRY}.txt`.
pub fn download_and_extract_url(url: &str, country: &str) -> Result<Vec<u8>> {
    let mut resp = ureq::get(url).call().map_err(|err| Error::Http {
        url: url.to_string(),
        message: err.to_string(),
    })?;
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD_BYTES)
        .read_to_vec()
        .map_err(|err| Error::Http {
            url: url.to_string(),
            message: err.to_string(),
        })?;

    if url.ends_with(".zip") {
        let mut archive = ZipArchive::new(Cursor::new(bytes))?;
        let inner_name = format!("{}.txt", country.to_ascii_uppercase());
        let mut entry = archive.by_name(&inner_name)?;
        let mut extracted = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut extracted)?;
        Ok(extracted)
    } else {
        Ok(bytes)
    }
}

/// Cycles through `urls` (substituting `{country}`) until one succeeds.
pub fn download_country_data(urls: &[String], country: &str) -> Result<Vec<u8>> {
    if urls.is_empty() {
        return Err(Error::EmptyDownloadUrls);
    }

    let country_upper = country.to_ascii_uppercase();
    for (idx, template) in urls.iter().enumerate() {
        let url = template.replace("{country}", &country_upper);
        match download_and_extract_url(&url, &country_upper) {
            Ok(bytes) => return Ok(bytes),
            Err(err @ Error::Http { .. }) => {
                if idx == urls.len() - 1 {
                    return Err(err);
                }
                eprintln!(
                    "Warning: download from {url} failed ({err}). Trying next URL in download list."
                );
            }
            Err(err) => return Err(err),
        }
    }

    Err(Error::EmptyDownloadUrls)
}

/// Loads `{COUNTRY}.txt` (and `{COUNTRY}-index.txt` when `unique == true`) into a single shared
/// [`StringPool`] so strings common to both tables are stored once.
pub(crate) fn load_country_compact(
    storage_dir: &Path,
    download_urls: &[String],
    country: &str,
    unique: bool,
) -> Result<(StringPool, Vec<CompactRow>, Option<Vec<CompactRow>>)> {
    let mut pool = StringPoolBuilder::new();
    let data_path = storage_dir.join(format!("{country}.txt"));

    let raw_rows = if data_path.exists() {
        let file = File::open(&data_path)?;
        parse_csv_compact(BufReader::new(file), &mut pool)?
    } else {
        let raw_bytes = download_country_data(download_urls, country)?;
        let rows = parse_tsv_compact(Cursor::new(raw_bytes), &mut pool)?;
        write_compact_csv(&data_path, &rows, &pool)?;
        rows
    };

    let indexed_rows = if unique {
        let index_path = index_path_for(&data_path);
        let rows = if index_path.exists() {
            let file = File::open(&index_path)?;
            parse_csv_compact(BufReader::new(file), &mut pool)?
        } else {
            let rows = build_unique_index_compact(&raw_rows, &mut pool);
            write_compact_csv(&index_path, &rows, &pool)?;
            rows
        };
        Some(rows)
    } else {
        None
    };

    Ok((pool.finish(), raw_rows, indexed_rows))
}

fn index_path_for(data_path: &Path) -> PathBuf {
    let s = data_path.to_string_lossy();
    if let Some(prefix) = s.strip_suffix(".txt") {
        PathBuf::from(format!("{prefix}-index.txt"))
    } else {
        data_path.with_extension("index.txt")
    }
}
