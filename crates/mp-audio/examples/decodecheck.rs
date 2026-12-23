//! Decodes every audio file under the given folders to the end, read-only and
//! with no audio device, and lists those the engine would report as `Failed`.
//! `cargo run -p mp-audio --example decodecheck -- <folder or file>...`

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use mp_audio::{DecodeCheck, decode_check};
use mp_core::AudioError;

/// The extensions and skipped folders of the library scan.
const EXTENSIONS: [&str; 10] = [
    "flac", "mp3", "m4a", "aac", "ogg", "opus", "wav", "wma", "aiff", "aif",
];
const SKIPPED: [&str; 8] = [
    "MusicPlayer",
    "node_modules",
    "Library",
    "Applications",
    "System",
    "private",
    "Network",
    "Volumes",
];

fn walk(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        println!("unreadable folder: {}", dir.display());
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if kind.is_dir() && depth < 14 && !SKIPPED.contains(&name.as_str()) {
            walk(&entry.path(), depth + 1, files);
        } else if kind.is_file() && EXTENSIONS.contains(&extension(&entry.path()).as_str()) {
            files.push(entry.path());
        }
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn main() {
    let mut files = Vec::new();
    for root in std::env::args_os().skip(1).map(PathBuf::from) {
        if root.is_file() {
            files.push(root);
        } else {
            walk(&root, 0, &mut files);
        }
    }
    files.sort();
    println!("{} files", files.len());

    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<(PathBuf, Result<DecodeCheck, AudioError>)>> = Mutex::default();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().saturating_sub(2));
    std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            scope.spawn(|| {
                while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let result = decode_check(path);
                    let mut results = results.lock().unwrap();
                    results.push((path.clone(), result));
                    if results.len().is_multiple_of(500) {
                        println!("... {}", results.len());
                    }
                }
            });
        }
    });

    let mut results = results.into_inner().unwrap();
    results.sort_by(|a, b| a.0.cmp(&b.0));
    let (mut ended, mut failed, mut unopened, mut guessed) = (0, 0, 0, 0);
    // Healthy files whose audio stops noticeably before the declared length.
    let mut short = Vec::new();
    // Error of each guessed MP3 length: actual minus guess.
    let mut guess_errors = Vec::new();
    for (path, result) in &results {
        match result {
            Err(error) => {
                unopened += 1;
                println!("LOAD   {}: {error}", path.display());
            }
            Ok(check) => {
                guessed += usize::from(!check.length_declared);
                if let Some(why) = &check.failed {
                    failed += 1;
                    println!(
                        "FAILED {}: {why} (decoded {:.2} of {:?} s)",
                        path.display(),
                        check.decoded,
                        check.declared
                    );
                } else {
                    ended += 1;
                    if let Some(declared) = check.declared
                        && !check.length_declared
                    {
                        guess_errors.push((check.decoded - declared, declared, path));
                    }
                    if let Some(declared) = check.declared
                        && check.length_declared
                        && declared - check.decoded > 0.1
                    {
                        short.push((declared - check.decoded, declared, path));
                    }
                }
            }
        }
    }
    short.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!("ended but more than 0.1 s short: {}", short.len());
    for (by, declared, path) in short.iter().take(15) {
        println!("  {by:.2} s of {declared:.1}: {}", path.display());
    }
    guess_errors.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
    let off = guess_errors.iter().filter(|g| g.0.abs() > 1.0).count();
    println!("guessed lengths more than 1 s wrong: {off}");
    for (by, declared, path) in guess_errors.iter().take(10) {
        println!(
            "  {by:+.2} s on a guess of {declared:.1}: {}",
            path.display()
        );
    }
    println!(
        "total {}: ended {ended}, failed {failed}, would not load {unopened}; \
         mp3 with a guessed length {guessed}",
        results.len()
    );
    for ext in EXTENSIONS {
        let count = results.iter().filter(|r| extension(&r.0) == ext).count();
        if count > 0 {
            println!("  {ext}: {count}");
        }
    }
}
