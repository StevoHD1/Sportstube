//! Decode benchmark from the command line:
//!
//!   cargo run --release -p stv-media --example decode_bench -- <clip> [streams] [frames] [bgra|v210]
//!
//! Prints the result as JSON. The app has the same test (Media check).
use stv_engine::PixelFormat;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(path) = args.get(1) else {
        eprintln!("usage: decode_bench <clip> [streams] [frames] [bgra|v210]");
        std::process::exit(2);
    };
    let streams = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1);
    let frames = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(300);
    let pixel = match args.get(4).map(String::as_str) {
        Some("bgra") => PixelFormat::Bgra8,
        _ => PixelFormat::V210,
    };
    match stv_media::bench::run(|| stv_media::open(path, pixel), pixel, streams, frames) {
        Ok(r) => println!("{}", serde_json::to_string_pretty(&r).unwrap_or_default()),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}
