use std::hint::black_box;
use std::time::Instant;

use pgeocode::{GeoDistance, LocationQuery, Nominatim, SearchColumn};

fn main() -> pgeocode::Result<()> {
    let t0 = Instant::now();
    let nomi = Nominatim::new("fr")?;
    let load_ms = t0.elapsed().as_secs_f64() * 1e3;

    // Ground-truth assertions against live Python pgeocode 0.5.0
    assert_eq!(nomi.raw_records().len(), 51_611);
    assert_eq!(nomi.records().len(), 20_418);

    let r75013 = nomi.query_postal_code("75013").expect("75013");
    assert_eq!(r75013.place_name, Some("Paris, Paris 13"));
    assert_eq!(r75013.state_name, Some("Île-de-France"));
    assert!((r75013.latitude.unwrap() - 48.8428).abs() < 1e-12);
    assert!((r75013.longitude.unwrap() - 2.35245).abs() < 1e-12);

    let r77160 = nomi.query_postal_code("77160").expect("77160");
    assert_eq!(
        r77160.place_name,
        Some(
            "Chalautre-la-Petite, Provins, Saint-Brice, Cucharmoy, Poigny, Chenoise, La Chapelle-Saint-Sulpice, Saint-Hilliers, Rouilly, Vulaines-lès-Provins, Mortery"
        )
    );
    assert!((r77160.latitude.unwrap() - 48.57462727272728).abs() < 1e-12);
    assert!((r77160.longitude.unwrap() - 3.2547454545454544).abs() < 1e-12);

    let gdist = GeoDistance::from_nominatim(nomi.clone());
    let d_paris_lyon = gdist.query_postal_code("75013", "69006");
    assert!((d_paris_lyon - 391.1945738124386).abs() < 1e-9);

    let fuzzy = nomi.query_location_with(&LocationQuery::new("Straasborg").fuzzy_threshold(80))?;
    assert_eq!(fuzzy.len(), 100);

    let state =
        nomi.query_location_with(&LocationQuery::new("île").column(SearchColumn::StateName))?;
    assert_eq!(state.len(), 100);

    let it = Nominatim::new("it")?;
    let naples = it.query_location("Napoli")?;
    assert_eq!(naples.len(), 32);

    let de = Nominatim::builder("de").unique(false).build()?;
    assert_eq!(de.query_postal_code_all("39167").len(), 8);

    // Benchmarks (matching Python bench_compare.py workload)
    let codes = [
        "75013", "69006", "91120", "67000", "31000", "77160", "99999",
    ];

    let iters = 100_000;
    let t0 = Instant::now();
    for _ in 0..iters {
        black_box(nomi.query_postal_code(black_box("75013")));
    }
    let single_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

    let batch_iters = 20_000;
    let t0 = Instant::now();
    for _ in 0..batch_iters {
        black_box(nomi.query_postal_codes(black_box(&codes)));
    }
    let batch_us = t0.elapsed().as_secs_f64() * 1e6 / batch_iters as f64;

    let loc_iters = 500;
    let t0 = Instant::now();
    for _ in 0..loc_iters {
        black_box(nomi.query_location(black_box("Strasbourg"))?);
    }
    let loc_us = t0.elapsed().as_secs_f64() * 1e6 / loc_iters as f64;

    let fuzzy_iters = 100;
    let fuzzy_q = LocationQuery::new("Straasborg").fuzzy_threshold(80);
    let t0 = Instant::now();
    for _ in 0..fuzzy_iters {
        black_box(nomi.query_location_with(black_box(&fuzzy_q))?);
    }
    let fuzzy_us = t0.elapsed().as_secs_f64() * 1e6 / fuzzy_iters as f64;

    let dist_iters = 100_000;
    let t0 = Instant::now();
    for _ in 0..dist_iters {
        black_box(gdist.query_postal_code(black_box("75013"), black_box("69006")));
    }
    let dist_us = t0.elapsed().as_secs_f64() * 1e6 / dist_iters as f64;

    println!("All Python ground-truth parity assertions PASSED!");
    println!("load_fr_ms:                  {load_ms:.2} ms");
    println!("query_postal_code_single_us: {single_us:.4} us");
    println!("query_postal_code_batch7_us: {batch_us:.4} us");
    println!("query_location_exact_us:     {loc_us:.2} us");
    println!("query_location_fuzzy_us:     {fuzzy_us:.2} us");
    println!("geo_distance_single_us:      {dist_us:.4} us");
    Ok(())
}
