//! Developer tool.
//!
//! `cargo run -p mp-library --example scan -- <music folder> <data folder> [--dump]`
//! scans (read-only for the music folder) and prints timings; `--dump` also
//! writes `<data folder>/dump.jsonl`, one record per file.
//!
//! `… --example scan -- --edit <file>` rewrites the title and genre of a file.
//! Use it on copies only.

use std::io::Write as _;
use std::path::PathBuf;
use std::time::Instant;

use mp_library::scan::{ScanOptions, scan};
use mp_library::tags::{TagPatch, read_raw, write_tags};
use mp_library::{index, thumbs};

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, file] = args.as_slice()
        && flag == "--edit"
    {
        let patch = TagPatch {
            title: Some("Edited Title".into()),
            genre: Some("R&B, Pop".into()),
            ..TagPatch::default()
        };
        return write_tags(&PathBuf::from(file), &patch).inspect_err(|e| {
            let mut cause = e
                .get_ref()
                .and_then(|inner| std::error::Error::source(inner));
            while let Some(c) = cause {
                eprintln!("cause: {c}");
                cause = c.source();
            }
        });
    }
    let (Some(root), Some(data)) = (args.first(), args.get(1)) else {
        eprintln!("usage: scan <music folder> <data folder> [--dump]");
        std::process::exit(2);
    };
    let (root, data) = (PathBuf::from(root), PathBuf::from(data));

    let t = Instant::now();
    let saved = index::load(&data);
    if let Some(library) = &saved {
        println!("index load: {:?} ({} tracks)", t.elapsed(), library.len());
    }

    let start = Instant::now();
    let mut first = None;
    let out = scan(&ScanOptions::new(root, data.clone()), &mut |p| {
        if first.is_none() {
            first = Some((start.elapsed(), p.len()));
        }
    })?;
    println!("scan: {:?}", start.elapsed());
    let pid = std::process::id().to_string();
    if let Ok(ps) = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid])
        .output()
    {
        println!(
            "resident after scan: {} KB",
            String::from_utf8_lossy(&ps.stdout).trim()
        );
    }
    if let Some((after, rows)) = first {
        println!("first partial: {after:?} ({rows} rows)");
    }
    let lib = &out.library;
    println!(
        "files {} parsed {} tracks {} duplicates {} ghosts {}",
        out.files,
        out.parsed,
        lib.len(),
        lib.duplicates.len(),
        lib.tracks.iter().filter(|t| t.ghost).count()
    );
    for w in &out.warnings {
        println!("warning: {w}");
    }
    let count = |f: &dyn Fn(&mp_core::Track) -> bool| lib.tracks.iter().filter(|t| f(t)).count();
    println!(
        "no art {} | duration 0 {} | art without thumbnail {}",
        count(&|t| t.art_path.is_none()),
        count(&|t| t.duration == 0),
        count(&|t| t
            .art_path
            .as_ref()
            .is_some_and(|a| { !thumbs::thumbnail_path(&data, a, thumbs::ROW_SIZE).is_file() }))
    );
    for file in [index::INDEX_FILE, index::CACHE_FILE] {
        println!(
            "{file}: {} bytes",
            std::fs::metadata(data.join(file))?.len()
        );
    }

    if args.iter().any(|a| a == "--dump") {
        let mut dump = std::io::BufWriter::new(std::fs::File::create(data.join("dump.jsonl"))?);
        for t in &lib.tracks {
            let raw = read_raw(&t.path);
            serde_json::to_writer(
                &mut dump,
                &serde_json::json!({ "path": t.path, "tags": raw }),
            )?;
            writeln!(dump)?;
        }
    }
    Ok(())
}
