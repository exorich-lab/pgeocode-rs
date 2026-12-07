//! Great-circle Haversine distance calculations and [`GeoDistance`].

use std::path::PathBuf;

use crate::data::EARTH_RADIUS;
use crate::error::{Error, Result};
use crate::nominatim::{Nominatim, NominatimBuilder};

/// Computes the great-circle (Haversine) distance in kilometers between two WGS84 points
/// specified in decimal degrees.
#[inline]
pub fn haversine_distance(lat1_deg: f64, lon1_deg: f64, lat2_deg: f64, lon2_deg: f64) -> f64 {
    let lat1 = lat1_deg.to_radians();
    let lon1 = lon1_deg.to_radians();
    let lat2 = lat2_deg.to_radians();
    let lon2 = lon2_deg.to_radians();

    let dlat = lat2 - lat1;
    let dlon = lon2 - lon1;

    let sin_dlat = (dlat / 2.0).sin();
    let sin_dlon = (dlon / 2.0).sin();
    let a = sin_dlat * sin_dlat + lat1.cos() * lat2.cos() * sin_dlon * sin_dlon;
    let c = 2.0 * a.sqrt().asin();
    EARTH_RADIUS * c
}

/// Computes great-circle distances in km for slices of `(latitude, longitude)` pairs in degrees.
///
/// Supports equal-length slices as well as 1-to-N and N-to-1 broadcasting.
pub fn haversine_distances(x: &[(f64, f64)], y: &[(f64, f64)]) -> Result<Vec<f64>> {
    if x.is_empty() && y.is_empty() {
        return Ok(Vec::new());
    }
    let len = if x.len() == y.len() {
        x.len()
    } else if x.len() == 1 {
        y.len()
    } else if y.len() == 1 {
        x.len()
    } else {
        return Err(Error::LengthMismatch {
            x_len: x.len(),
            y_len: y.len(),
        });
    };

    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let (x_lat, x_lon) = x[if x.len() == 1 { 0 } else { i }];
        let (y_lat, y_lon) = y[if y.len() == 1 { 0 } else { i }];
        out.push(haversine_distance(x_lat, x_lon, y_lat, y_lon));
    }
    Ok(out)
}

/// Builder for [`GeoDistance`].
#[derive(Debug, Clone)]
pub struct GeoDistanceBuilder {
    inner: NominatimBuilder,
}

impl GeoDistanceBuilder {
    /// Starts a builder for the given ISO country code (case-insensitive).
    pub fn new(country: impl Into<String>) -> Self {
        Self {
            inner: NominatimBuilder::new(country).unique(true),
        }
    }

    /// Overrides the cache directory.
    pub fn data_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.inner = self.inner.data_dir(dir);
        self
    }

    /// Overrides the ordered download URL templates.
    pub fn download_urls<I, S>(mut self, urls: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.inner = self.inner.download_urls(urls);
        self
    }

    /// Builds [`GeoDistance`].
    pub fn build(self) -> Result<GeoDistance> {
        Ok(GeoDistance {
            nominatim: self.inner.build()?,
        })
    }
}

/// Great-circle distance calculator between postal codes within a country.
#[derive(Debug, Clone)]
pub struct GeoDistance {
    nominatim: Nominatim,
}

impl GeoDistance {
    /// Creates a `GeoDistance` calculator for `country` (using default cache and mirrors).
    pub fn new(country: &str) -> Result<Self> {
        GeoDistanceBuilder::new(country).build()
    }

    /// Returns a [`GeoDistanceBuilder`] to customize cache directory or download mirrors.
    pub fn builder(country: impl Into<String>) -> GeoDistanceBuilder {
        GeoDistanceBuilder::new(country)
    }

    /// Wraps an existing [`Nominatim`] instance.
    pub fn from_nominatim(nominatim: Nominatim) -> Self {
        Self { nominatim }
    }

    /// Accesses the underlying [`Nominatim`] geocoder.
    pub fn nominatim(&self) -> &Nominatim {
        &self.nominatim
    }

    /// Distance in kilometers between two postal codes, or `f64::NAN` if either code is unknown
    /// or lacks coordinates.
    pub fn query_postal_code(&self, x: &str, y: &str) -> f64 {
        let (x_lat, x_lon) = self.coords_of(x);
        let (y_lat, y_lon) = self.coords_of(y);
        haversine_distance(x_lat, x_lon, y_lat, y_lon)
    }

    /// Batch distance calculation in kilometers between slices of postal codes.
    ///
    /// Supports equal-length slices as well as 1-to-N and N-to-1 broadcasting.
    pub fn query_postal_codes<S1: AsRef<str>, S2: AsRef<str>>(
        &self,
        x: &[S1],
        y: &[S2],
    ) -> Result<Vec<f64>> {
        let x_coords: Vec<(f64, f64)> = x.iter().map(|c| self.coords_of(c.as_ref())).collect();
        let y_coords: Vec<(f64, f64)> = y.iter().map(|c| self.coords_of(c.as_ref())).collect();
        haversine_distances(&x_coords, &y_coords)
    }

    fn coords_of(&self, code: &str) -> (f64, f64) {
        self.nominatim.lookup_coords(code)
    }
}
