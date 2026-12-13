//! For rust/tools/dedup_parity.py: `dedupscan DB scan SAME REVIEW [IDS]` prints dedup::scan's answer, and
//! `dedupscan DB compare A B` dedup::compare's, as the server writes JSON.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let st = fusion_catalogue::Store::new(&args[1])
        .and_then(fusion_catalogue::Store::open)
        .unwrap_or_else(|e| panic!("opening {}: {}", args[1], e.message));
    let out = match args[2].as_str() {
        "scan" => {
            let same: f64 = args[3].parse().unwrap_or(0.97);
            let review: f64 = args[4].parse().unwrap_or(0.8);
            let ids: Option<Vec<i64>> = args
                .get(5)
                .map(|t| t.split(',').filter_map(|x| x.parse().ok()).collect());
            fusion_reads::dedup::scan(&st, ids.as_deref(), same, review, &|_| {}, &|_, _| {})
        }
        _ => fusion_reads::dedup::compare(
            &st,
            args[3].parse().unwrap_or(0),
            args[4].parse().unwrap_or(0),
        ),
    };
    match out {
        Ok(v) => println!("{}", fusion_reads::db::dumps_u(&v)),
        Err(e) => println!("{{\"error\": \"{}: {}\"}}", e.kind, e.message),
    }
}
