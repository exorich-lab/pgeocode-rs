use std::collections::HashSet;
use std::io::{Cursor, Read, Write};
use std::net::TcpListener;
use std::thread;

use pgeocode::{
    COUNTRIES_VALID, Error, GeoDistance, LocationQuery, Nominatim, PostalRecord, SearchColumn,
    build_unique_index, download_and_extract_url, haversine_distance, haversine_distances,
};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn spawn_single_response_server(status_line: &'static str, body: Vec<u8>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local port");
    let addr = listener.local_addr().expect("local addr");
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut req_buf = [0u8; 2048];
            let _ = stream.read(&mut req_buf);
            let header = format!(
                "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });
    format!("http://{addr}")
}

#[test]
fn test_countries() {
    let cases = [
        ("FR", "91120", "Palaiseau", "67000", "Strasbourg", 400.0),
        ("GB", "WC2N 5DU", "London", "BT1 5GS", "Belfast", 518.0),
        ("AU", "6837", "Perth", "3000", "melbourne", 2722.0),
        ("AU", "6837", "Perth", "2600", "Barton", 3089.0),
        ("US", "60605", "Chicago", "94103", "San Francisco", 2984.0),
        ("CA", "M5R 1X8", "Toronto", "H2Z 1A7", "Montreal", 503.0),
    ];

    for (country, pc1, loc1, pc2, loc2, expected_dist) in cases {
        let nomi = Nominatim::new(country).unwrap_or_else(|e| panic!("{country}: {e}"));

        let r1 = nomi
            .query_postal_code(pc1)
            .unwrap_or_else(|| panic!("{country} {pc1} missing"));
        let name1 = r1.place_name.unwrap_or("").to_lowercase();
        assert!(
            name1.contains(&loc1.to_lowercase()),
            "{country} {pc1}: expected '{loc1}' in '{name1}'"
        );
        assert_eq!(r1.country_code, Some(country));

        let r2 = nomi
            .query_postal_code(pc2)
            .unwrap_or_else(|| panic!("{country} {pc2} missing"));
        let name2 = r2.place_name.unwrap_or("").to_lowercase();
        assert!(
            name2.contains(&loc2.to_lowercase()),
            "{country} {pc2}: expected '{loc2}' in '{name2}'"
        );

        let gdist = GeoDistance::from_nominatim(nomi);
        let dist = gdist.query_postal_code(pc1, pc2);
        assert!(
            (dist - expected_dist).abs() <= 5.0,
            "{country}: expected ~{expected_dist}, got {dist}"
        );
    }
}

#[test]
fn test_download_dataset_and_cache_reload() {
    let dir = TempDir::new().expect("tempdir");
    assert!(!dir.path().join("FR.txt").exists());

    let nomi = Nominatim::builder("fr")
        .data_dir(dir.path())
        .build()
        .expect("download FR");
    assert!(dir.path().join("FR.txt").exists());
    assert!(dir.path().join("FR-index.txt").exists());

    let res = nomi.query_postal_code("77160").expect("77160");
    assert!(res.place_name.unwrap_or("").split(',').count() > 1);

    // Reload from cached CSV without network access
    let nomi2 = Nominatim::builder("fr")
        .data_dir(dir.path())
        .download_urls(Vec::<String>::new())
        .build()
        .expect("reload FR from cache");
    let res2 = nomi2.query_postal_code("77160").expect("77160 cached");

    assert_eq!(nomi.raw_records().len(), nomi2.raw_records().len());
    assert_eq!(nomi.records().len(), nomi2.records().len());
    assert_eq!(res.place_name, res2.place_name);
    assert!(
        (res.latitude.unwrap() - res2.latitude.unwrap()).abs() < 1e-12
            && (res.longitude.unwrap() - res2.longitude.unwrap()).abs() < 1e-12
    );
}

#[test]
fn test_nominatim_query_postal_code() {
    let nomi = Nominatim::new("fr").expect("FR");

    let batch = nomi.query_postal_codes(&["91120"]);
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].place_name.as_deref(), Some("Palaiseau"));

    let single = nomi.query_postal_code("91120").expect("91120");
    assert_eq!(single.place_name, Some("Palaiseau"));

    let multi = nomi.query_postal_codes(&["33625", "31000", "99999"]);
    assert_eq!(multi.len(), 3);
    assert!(multi[2].latitude.is_none());
    assert!(!multi[2].is_found());
}

#[test]
fn test_nominatim_query_postal_code_multiple() {
    let nomi = Nominatim::builder("de").unique(false).build().expect("DE");
    let expected: HashSet<&str> = [
        "Wellen",
        "Groß Rodensleben",
        "Irxleben",
        "Eichenbarleben",
        "Klein Rodensleben",
        "Niederndodeleben",
        "Hohendodeleben",
        "Ochtmersleben",
    ]
    .into_iter()
    .collect();

    let res = nomi.query_postal_code_all("39167");
    assert_eq!(res.len(), expected.len());
    for row in res {
        let place = row.place_name.expect("place_name");
        assert!(expected.contains(place), "unexpected place {place}");
    }
}

#[test]
fn test_nominatim_distance_postal_code() {
    let gdist = GeoDistance::new("fr").expect("FR");

    assert_eq!(gdist.query_postal_code("91120", "91120"), 0.0);

    let dist = gdist.query_postal_code("91120", "67000");
    assert!(dist.is_finite());
    assert!((dist - 400.0).abs() <= 4.5);

    let d1 = gdist
        .query_postal_codes(&["91120"], &["31000", "67000"])
        .expect("1-to-N");
    assert_eq!(d1.len(), 2);
    assert!(d1.iter().all(|v| v.is_finite()));

    let d2 = gdist
        .query_postal_codes(&["31000", "67000"], &["91120"])
        .expect("N-to-1");
    assert_eq!(d2.len(), 2);
    assert!(d2.iter().all(|v| v.is_finite()));

    let d3 = gdist
        .query_postal_codes(&["31000", "67000"], &["67000", "31000"])
        .expect("symmetric");
    assert_eq!(d3.len(), 2);
    assert_eq!(d3[0], d3[1]);

    let err = gdist
        .query_postal_codes(&["31000", "67000"], &["91120", "75001", "69006"])
        .unwrap_err();
    assert!(matches!(err, Error::LengthMismatch { x_len: 2, y_len: 3 }));

    assert!(gdist.query_postal_code("91120", "99999").is_nan());
}

#[test]
fn test_query_location_exact() {
    let nomi = Nominatim::new("fr").expect("FR");

    let res = nomi.query_location("Strasbourg").expect("Strasbourg");
    assert!(!res.is_empty());

    let empty = nomi
        .query_location("182581stisdgsg21191t..,,,,,,,,,,")
        .expect("empty");
    assert!(empty.is_empty());

    let state = nomi
        .query_location_with(&LocationQuery::new("île").column(SearchColumn::StateName))
        .expect("state_name");
    let unique_states: HashSet<&str> = state.iter().filter_map(|r| r.state_name).collect();
    assert_eq!(unique_states, HashSet::from(["Île-de-France"]));
}

#[test]
fn test_location_naples_preserves_na_county_code() {
    let nomi = Nominatim::new("it").expect("IT");
    let res = nomi.query_location("Napoli").expect("Napoli");
    assert!(!res.is_empty());
    let counties: HashSet<&str> = res.iter().filter_map(|r| r.county_name).collect();
    let codes: HashSet<&str> = res.iter().filter_map(|r| r.county_code).collect();
    assert_eq!(counties, HashSet::from(["Napoli"]));
    assert_eq!(codes, HashSet::from(["NA"]));
}

#[test]
fn test_query_location_fuzzy() {
    let nomi = Nominatim::new("fr").expect("FR");
    let res = nomi
        .query_location_with(&LocationQuery::new("Straasborg").fuzzy_threshold(80))
        .expect("fuzzy");
    assert!(!res.is_empty());
    let places: HashSet<&str> = res.iter().filter_map(|r| r.place_name).collect();
    assert_eq!(places, HashSet::from(["Strasbourg"]));
}

#[test]
fn test_unique_index_centroid_regression() {
    let rec = |pc: &str, lat: f64, lon: f64, name: &str, code: &str, acc: u8| PostalRecord {
        country_code: Some(code.to_string()),
        postal_code: pc.to_string(),
        place_name: Some(name.to_string()),
        state_name: Some(name.to_string()),
        state_code: Some(code.to_string()),
        county_name: Some(name.to_string()),
        county_code: Some(code.to_string()),
        community_name: Some(name.to_string()),
        community_code: Some(code.to_string()),
        latitude: Some(lat),
        longitude: Some(lon),
        accuracy: Some(acc),
    };

    let raw = vec![
        rec("1", 1.0, 5.0, "a", "1", 1),
        rec("1", 2.0, 6.0, "b", "2", 2),
        rec("2", 3.0, 7.0, "c", "3", 3),
        rec("2", 4.0, 8.0, "d", "4", 4),
    ];

    let indexed = build_unique_index(&raw);
    assert_eq!(indexed.len(), 2);

    assert_eq!(indexed[0].postal_code, "1");
    assert_eq!(indexed[0].latitude, Some(1.5));
    assert_eq!(indexed[0].longitude, Some(5.5));
    assert_eq!(indexed[0].place_name.as_deref(), Some("a, b"));
    assert_eq!(indexed[0].state_name.as_deref(), Some("a"));
    assert_eq!(indexed[0].accuracy, Some(1));

    assert_eq!(indexed[1].postal_code, "2");
    assert_eq!(indexed[1].latitude, Some(3.5));
    assert_eq!(indexed[1].longitude, Some(7.5));
    assert_eq!(indexed[1].place_name.as_deref(), Some("c, d"));
    assert_eq!(indexed[1].state_name.as_deref(), Some("c"));
    assert_eq!(indexed[1].accuracy, Some(3));
}

#[test]
fn test_http_extract_plain_zip_404_and_fallback() {
    // 1. Plain file
    let plain_base = spawn_single_response_server("200 OK", b"{\"a\": 1}".to_vec());
    let plain = download_and_extract_url(&format!("{plain_base}/fr.txt"), "fr").expect("plain");
    assert_eq!(plain, b"{\"a\": 1}");

    // 2. Zip archive containing FR.txt
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = ZipWriter::new(&mut zip_buf);
        zw.start_file("FR.txt", SimpleFileOptions::default())
            .expect("start zip entry");
        zw.write_all(
            b"FR\t75001\tParis\tIle-de-France\t11\tParis\t75\tParis\t751\t48.8592\t2.3417\t5\n",
        )
        .expect("write zip entry");
        zw.finish().expect("finish zip");
    }
    let zip_bytes = zip_buf.into_inner();
    let zip_base = spawn_single_response_server("200 OK", zip_bytes.clone());
    let extracted = download_and_extract_url(&format!("{zip_base}/fr.zip"), "fr").expect("zip");
    assert!(std::str::from_utf8(&extracted).unwrap().contains("75001"));

    // 3. 404 returns Error::Http
    let dir = TempDir::new().expect("tempdir");
    let err_base = spawn_single_response_server("404 Not Found", Vec::new());
    let err = Nominatim::builder("fr")
        .data_dir(dir.path())
        .download_urls([format!("{err_base}/{{country}}.zip")])
        .build()
        .unwrap_err();
    assert!(matches!(err, Error::Http { .. }));

    // 4. First URL 404 falls back to second URL
    let dir2 = TempDir::new().expect("tempdir2");
    let fail_base = spawn_single_response_server("404 Not Found", Vec::new());
    let ok_base = spawn_single_response_server("200 OK", zip_bytes);
    let nomi = Nominatim::builder("fr")
        .data_dir(dir2.path())
        .download_urls([
            format!("{fail_base}/{{country}}.txt"),
            format!("{ok_base}/{{country}}.zip"),
        ])
        .build()
        .expect("fallback succeeds");
    assert_eq!(
        nomi.query_postal_code("75001").and_then(|r| r.place_name),
        Some("Paris")
    );
}

#[test]
fn test_errors_and_haversine() {
    assert_eq!(COUNTRIES_VALID.len(), 125);
    assert!(COUNTRIES_VALID.windows(2).all(|w| w[0] < w[1]));

    assert!(matches!(
        Nominatim::new("ZZ"),
        Err(Error::UnknownCountry(ref c)) if c == "ZZ"
    ));

    let d = haversine_distance(48.8322, 2.3561, 45.7679, 4.8506);
    assert!((d - 389.1564869718877).abs() < 1e-9);

    let batch = haversine_distances(
        &[(48.8322, 2.3561)],
        &[(45.7679, 4.8506), (48.5839, 7.7455)],
    )
    .expect("broadcast");
    assert_eq!(batch.len(), 2);
    assert!((batch[0] - 389.1564869718877).abs() < 1e-9);
    assert!((batch[1] - 396.3381010703201).abs() < 1e-9);
}

#[test]
#[ignore = "slow network test: downloads and verifies all 125 countries"]
fn test_all_countries_download() {
    use std::sync::{Arc, Mutex};

    type CountryOutcome = (&'static str, Result<(usize, usize), String>);

    let dir = TempDir::new().expect("tempdir");
    let queue: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(COUNTRIES_VALID.to_vec()));
    let results: Arc<Mutex<Vec<CountryOutcome>>> = Arc::new(Mutex::new(Vec::new()));

    let workers = 8;
    thread::scope(|s| {
        for _ in 0..workers {
            let queue = Arc::clone(&queue);
            let results = Arc::clone(&results);
            let dir_path = dir.path().to_path_buf();
            s.spawn(move || {
                loop {
                    let country = {
                        let mut q = queue.lock().expect("lock queue");
                        q.pop()
                    };
                    let Some(country) = country else { break };
                    let outcome = Nominatim::builder(country)
                        .data_dir(&dir_path)
                        .build()
                        .map(|nomi| {
                            let _ = nomi.query_postal_code("00000");
                            (nomi.raw_records().len(), nomi.records().len())
                        })
                        .map_err(|e| e.to_string());
                    results
                        .lock()
                        .expect("lock results")
                        .push((country, outcome));
                }
            });
        }
    });

    let mut results = Arc::try_unwrap(results).unwrap().into_inner().unwrap();
    results.sort_by_key(|(c, _)| *c);

    let mut failures = Vec::new();
    let mut total_raw = 0usize;
    let mut total_unique = 0usize;
    for (country, res) in &results {
        match res {
            Ok((raw, uniq)) => {
                total_raw += raw;
                total_unique += uniq;
                assert!(*raw > 0, "{country} returned 0 raw rows");
                assert!(*uniq > 0, "{country} returned 0 unique rows");
            }
            Err(err) => failures.push((*country, err.clone())),
        }
    }

    println!(
        "Downloaded and verified {}/{} countries ({total_raw} raw rows, {total_unique} unique postal codes)",
        results.len() - failures.len(),
        COUNTRIES_VALID.len()
    );
    assert!(
        failures.is_empty(),
        "Failed countries ({}): {failures:#?}",
        failures.len()
    );
}
