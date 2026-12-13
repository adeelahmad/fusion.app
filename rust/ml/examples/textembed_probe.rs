//! `textembed_probe CACHE TEXTS.json`: fastembed's local vectors for the texts, as JSON (for comparing
//! with Python fastembed's).
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [cache, texts] = args.as_slice() else {
        eprintln!("usage: textembed_probe CACHE TEXTS.json");
        std::process::exit(2);
    };
    let texts: Vec<String> = match std::fs::read_to_string(texts).map(|t| serde_json::from_str(&t))
    {
        Ok(Ok(t)) => t,
        _ => {
            eprintln!("can't read {texts}");
            std::process::exit(2);
        }
    };
    let model = "sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2";
    match fusion_ml::textembed::fastembed(model, std::path::Path::new(cache), &texts) {
        Some(Ok(v)) => println!("{}", serde_json::to_string(&v).unwrap_or_default()),
        Some(Err(e)) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
        None => std::process::exit(3),
    }
}
