//! Offline postal code and place-name lookup (`Nominatim`).

use std::borrow::Cow;
use std::path::PathBuf;

use rapidfuzz::fuzz::RatioBatchComparator;
use regex::RegexBuilder;

use crate::data::{
    CompactRow, DEFAULT_DOWNLOAD_URLS, PostalRecord, PostalRecordRef, RecordIter, SearchColumn,
    StringPool, StringPoolBuilder, build_unique_index_compact, default_storage_dir,
    intern_owned_records, is_valid_country, load_country_compact,
};
use crate::error::{Error, Result};

/// Query options for [`Nominatim::query_location_with`].
#[derive(Debug, Clone)]
pub struct LocationQuery<'a> {
    /// Text (or regex pattern) to search for.
    pub name: &'a str,
    /// Maximum number of matching rows to return (default: `100`).
    pub top_k: usize,
    /// Optional fuzzy similarity lower bound in `0..=100` (used only when exact/regex search yields no rows).
    pub fuzzy_threshold: Option<u8>,
    /// Column to search (default: [`SearchColumn::PlaceName`]).
    pub column: SearchColumn,
}

impl<'a> LocationQuery<'a> {
    /// Creates a location query with defaults (`top_k = 100`, `fuzzy_threshold = None`, `column = PlaceName`).
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            top_k: 100,
            fuzzy_threshold: None,
            column: SearchColumn::PlaceName,
        }
    }

    /// Sets the maximum number of rows returned.
    pub fn top_k(mut self, top_k: usize) -> Self {
        self.top_k = top_k;
        self
    }

    /// Enables fuzzy fallback search with the given similarity threshold (`0..=100`).
    pub fn fuzzy_threshold(mut self, threshold: u8) -> Self {
        self.fuzzy_threshold = Some(threshold);
        self
    }

    /// Selects which column to search.
    pub fn column(mut self, column: SearchColumn) -> Self {
        self.column = column;
        self
    }
}

/// Builder for configuring [`Nominatim`].
#[derive(Debug, Clone)]
pub struct NominatimBuilder {
    country: String,
    unique: bool,
    data_dir: Option<PathBuf>,
    download_urls: Option<Vec<String>>,
}

impl NominatimBuilder {
    /// Starts a builder for the given ISO country code (case-insensitive).
    pub fn new(country: impl Into<String>) -> Self {
        Self {
            country: country.into(),
            unique: true,
            data_dir: None,
            download_urls: None,
        }
    }

    /// When `true` (default), merges duplicate postal codes into a single centroid entry.
    pub fn unique(mut self, unique: bool) -> Self {
        self.unique = unique;
        self
    }

    /// Overrides the cache directory (defaults to `PGEOCODE_DATA_DIR` or `~/.cache/pgeocode`).
    pub fn data_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.data_dir = Some(dir.into());
        self
    }

    /// Overrides the ordered list of download URL templates (`{country}` placeholder).
    pub fn download_urls<I, S>(mut self, urls: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.download_urls = Some(urls.into_iter().map(Into::into).collect());
        self
    }

    /// Loads or downloads the dataset and builds [`Nominatim`].
    pub fn build(self) -> Result<Nominatim> {
        let country = validate_country(&self.country)?;
        let storage_dir = self.data_dir.unwrap_or_else(default_storage_dir);
        let urls = self.download_urls.unwrap_or_else(|| {
            DEFAULT_DOWNLOAD_URLS
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        });

        let (pool, raw_rows, indexed_rows) =
            load_country_compact(&storage_dir, &urls, &country, self.unique)?;
        Ok(Nominatim::assemble(
            country,
            self.unique,
            pool,
            raw_rows,
            indexed_rows,
        ))
    }
}

/// Offline postal code and place-name geocoder backed by GeoNames data.
#[derive(Debug, Clone)]
pub struct Nominatim {
    country: String,
    unique: bool,
    pool: StringPool,
    raw_rows: Vec<CompactRow>,
    indexed_rows: Option<Vec<CompactRow>>,
    /// Sorted row indices into `raw_rows` (populated only when `unique == false`).
    multi_order: Vec<u32>,
}

impl Nominatim {
    /// Creates a `Nominatim` instance for `country` (`unique = true`, default cache and mirrors).
    pub fn new(country: &str) -> Result<Self> {
        NominatimBuilder::new(country).build()
    }

    /// Returns a [`NominatimBuilder`] to customize `unique`, cache directory, or download mirrors.
    pub fn builder(country: impl Into<String>) -> NominatimBuilder {
        NominatimBuilder::new(country)
    }

    /// Constructs a `Nominatim` instance directly from in-memory records (no disk or network I/O).
    pub fn from_records(
        country: &str,
        raw_records: Vec<PostalRecord>,
        unique: bool,
    ) -> Result<Self> {
        let country = validate_country(country)?;
        let mut pool_builder = StringPoolBuilder::new();
        let raw_rows = intern_owned_records(&raw_records, &mut pool_builder);
        let indexed_rows = if unique {
            Some(build_unique_index_compact(&raw_rows, &mut pool_builder))
        } else {
            None
        };
        Ok(Self::assemble(
            country,
            unique,
            pool_builder.finish(),
            raw_rows,
            indexed_rows,
        ))
    }

    fn assemble(
        country: String,
        unique: bool,
        pool: StringPool,
        raw_rows: Vec<CompactRow>,
        mut indexed_rows: Option<Vec<CompactRow>>,
    ) -> Self {
        let mut multi_order = Vec::new();

        if let Some(ref mut indexed) = indexed_rows {
            // Ensure sorted ascending by postal_code so binary search requires zero extra memory.
            let already_sorted = indexed.windows(2).all(|w| {
                pool.get_or_empty(w[0].postal_code) <= pool.get_or_empty(w[1].postal_code)
            });
            if !already_sorted {
                indexed.sort_by(|a, b| {
                    pool.get_or_empty(a.postal_code)
                        .cmp(pool.get_or_empty(b.postal_code))
                });
            }
        } else {
            multi_order = (0..raw_rows.len() as u32).collect();
            // Stable sort preserves original row order within identical postal codes.
            multi_order.sort_by(|&a, &b| {
                pool.get_or_empty(raw_rows[a as usize].postal_code)
                    .cmp(pool.get_or_empty(raw_rows[b as usize].postal_code))
            });
            multi_order.shrink_to_fit();
        }

        Self {
            country,
            unique,
            pool,
            raw_rows,
            indexed_rows,
            multi_order,
        }
    }

    /// Uppercase ISO country code for this instance.
    pub fn country(&self) -> &str {
        &self.country
    }

    /// Whether duplicate postal codes are merged into a single entry.
    pub fn is_unique(&self) -> bool {
        self.unique
    }

    /// Iterator over active records (indexed if `unique == true`, otherwise raw records).
    pub fn records(&self) -> RecordIter<'_> {
        let rows = self.indexed_rows.as_deref().unwrap_or(&self.raw_rows);
        RecordIter::new(&self.pool, rows)
    }

    /// Iterator over unmerged raw GeoNames records.
    pub fn raw_records(&self) -> RecordIter<'_> {
        RecordIter::new(&self.pool, &self.raw_rows)
    }

    /// Normalizes a postal code for this country (uppercase; prefix-only for `GB`, `IE`, `CA`).
    pub fn normalize_postal_code(&self, code: &str) -> String {
        self.normalize_cow(code).into_owned()
    }

    #[inline]
    fn normalize_cow<'a>(&self, code: &'a str) -> Cow<'a, str> {
        let token = if matches!(self.country.as_str(), "GB" | "IE" | "CA") {
            code.split_whitespace().next().unwrap_or("")
        } else {
            code
        };
        if token.bytes().all(|b| !b.is_ascii_lowercase() && b < 0x80) {
            Cow::Borrowed(token)
        } else {
            Cow::Owned(token.to_uppercase())
        }
    }

    #[inline]
    fn find_indexed_row(&self, key: &str) -> Option<&CompactRow> {
        let indexed = self.indexed_rows.as_deref()?;
        indexed
            .binary_search_by(|row| self.pool.get_or_empty(row.postal_code).cmp(key))
            .ok()
            .map(|idx| &indexed[idx])
    }

    #[inline]
    fn find_multi_range(&self, key: &str) -> &[u32] {
        let start = self.multi_order.partition_point(|&idx| {
            self.pool
                .get_or_empty(self.raw_rows[idx as usize].postal_code)
                < key
        });
        let end = start
            + self.multi_order[start..].partition_point(|&idx| {
                self.pool
                    .get_or_empty(self.raw_rows[idx as usize].postal_code)
                    == key
            });
        &self.multi_order[start..end]
    }

    #[inline]
    pub(crate) fn lookup_coords(&self, code: &str) -> (f64, f64) {
        let key = self.normalize_cow(code);
        if let Some(row) = self.find_indexed_row(key.as_ref()) {
            (row.latitude, row.longitude)
        } else if self.indexed_rows.is_none() {
            if let Some(&first) = self.find_multi_range(key.as_ref()).first() {
                let row = &self.raw_rows[first as usize];
                (row.latitude, row.longitude)
            } else {
                (f64::NAN, f64::NAN)
            }
        } else {
            (f64::NAN, f64::NAN)
        }
    }

    /// Fast zero-allocation lookup for a single postal code.
    ///
    /// Returns a borrowed [`PostalRecordRef`] (`Some`) or `None` if not found.
    /// When `unique == false`, returns the first matching record; use
    /// [`Self::query_postal_code_all`] to retrieve every match.
    pub fn query_postal_code(&self, code: &str) -> Option<PostalRecordRef<'_>> {
        let key = self.normalize_cow(code);
        if let Some(row) = self.find_indexed_row(key.as_ref()) {
            Some(row.as_ref(&self.pool))
        } else if self.indexed_rows.is_none() {
            self.find_multi_range(key.as_ref())
                .first()
                .map(|&idx| self.raw_rows[idx as usize].as_ref(&self.pool))
        } else {
            None
        }
    }

    /// Lookup returning all records matching `code` (useful when `unique == false`).
    pub fn query_postal_code_all(&self, code: &str) -> Vec<PostalRecordRef<'_>> {
        let key = self.normalize_cow(code);
        if let Some(row) = self.find_indexed_row(key.as_ref()) {
            vec![row.as_ref(&self.pool)]
        } else if self.indexed_rows.is_none() {
            self.find_multi_range(key.as_ref())
                .iter()
                .map(|&idx| self.raw_rows[idx as usize].as_ref(&self.pool))
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Batch postal-code lookup with left-join semantics matching Python `pgeocode`.
    ///
    /// Preserves input order, emits [`PostalRecord::not_found`] for unknown codes,
    /// and expands multiple rows per code when `unique == false`.
    pub fn query_postal_codes<S: AsRef<str>>(&self, codes: &[S]) -> Vec<PostalRecord> {
        let mut out = Vec::with_capacity(codes.len());
        for raw_code in codes {
            let key = self.normalize_cow(raw_code.as_ref());
            if self.indexed_rows.is_some() {
                match self.find_indexed_row(key.as_ref()) {
                    Some(row) => out.push(row.as_ref(&self.pool).to_owned_record()),
                    None => out.push(PostalRecord::not_found(key.into_owned())),
                }
            } else {
                let indices = self.find_multi_range(key.as_ref());
                if indices.is_empty() {
                    out.push(PostalRecord::not_found(key.into_owned()));
                } else {
                    for &idx in indices {
                        out.push(
                            self.raw_rows[idx as usize]
                                .as_ref(&self.pool)
                                .to_owned_record(),
                        );
                    }
                }
            }
        }
        out
    }

    /// Case-insensitive place-name search (up to 100 results, no fuzzy fallback).
    pub fn query_location(&self, name: &str) -> Result<Vec<PostalRecordRef<'_>>> {
        self.query_location_with(&LocationQuery::new(name))
    }

    /// Flexible location search with configurable `top_k`, `fuzzy_threshold`, and target `column`.
    ///
    /// Searches raw records (even when `unique == true`), matching Python `pgeocode`.
    pub fn query_location_with(
        &self,
        query: &LocationQuery<'_>,
    ) -> Result<Vec<PostalRecordRef<'_>>> {
        if query.top_k == 0 {
            return Ok(Vec::new());
        }

        let re = RegexBuilder::new(query.name)
            .case_insensitive(true)
            .build()?;

        let mut matches = Vec::new();
        for row in &self.raw_rows {
            if let Some(val) = row.column_str(&self.pool, query.column)
                && re.is_match(val.as_ref())
            {
                matches.push(row.as_ref(&self.pool));
                if matches.len() >= query.top_k {
                    return Ok(matches);
                }
            }
        }

        if !matches.is_empty() {
            return Ok(matches);
        }

        if let Some(threshold) = query.fuzzy_threshold {
            let threshold_f = f64::from(threshold);
            let scorer = RatioBatchComparator::new(query.name.chars());
            for row in &self.raw_rows {
                let text = row.column_str(&self.pool, query.column);
                let candidate = text.as_deref().unwrap_or("nan");
                let score = (scorer.similarity(candidate.chars()) * 100.0).round_ties_even();
                if score >= threshold_f {
                    matches.push(row.as_ref(&self.pool));
                    if matches.len() >= query.top_k {
                        break;
                    }
                }
            }
        }

        Ok(matches)
    }
}

fn validate_country(country: &str) -> Result<String> {
    let upper = country.to_ascii_uppercase();
    if !is_valid_country(&upper) {
        return Err(Error::UnknownCountry(upper));
    }
    if upper == "AR" {
        eprintln!(
            "Warning: The Argentina data file contains 4-digit postal codes which were replaced with a new system in 1999."
        );
    }
    Ok(upper)
}
