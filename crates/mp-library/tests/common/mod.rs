//! Shared fixtures: the demo library and small files made with ffmpeg. All of
//! it lives under `target/testdata/` or a temporary folder.
#![allow(dead_code)]

mod demo;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

pub fn testdata() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/testdata");
    fs::create_dir_all(&dir).expect("testdata");
    dir
}

/// The 48-track demo library, built on first use.
pub fn demo() -> PathBuf {
    static BUILD: Mutex<()> = Mutex::new(());
    let _guard = BUILD.lock().unwrap_or_else(|e| e.into_inner());
    let dir = testdata().join("demo");
    if !dir.join("music").is_dir() {
        // Built aside and renamed, so an interrupted run leaves nothing partial.
        let new = tempfile::tempdir_in(testdata()).expect("temp");
        demo::build(new.path()).expect("the demo library is built");
        fs::create_dir_all(&dir).expect("folder");
        fs::rename(new.path().join("music"), dir.join("music")).expect("rename");
    }
    dir.join("music")
}

pub fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("folder");
    for entry in fs::read_dir(from).expect("readable") {
        let entry = entry.expect("entry");
        let dest = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_tree(&entry.path(), &dest);
        } else {
            fs::copy(entry.path(), dest).expect("copy");
        }
    }
}

/// A second of a tone, in the format of `out`'s extension.
pub fn tone(out: &Path, seconds: u32, tags: &[(&str, &str)]) {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:duration={seconds}"))
        .args(["-ar", "48000"]);
    if out.extension().is_some_and(|e| e == "opus") {
        cmd.args(["-c:a", "libopus"]);
    }
    if out.extension().is_some_and(|e| e == "ogg") {
        // Without this ffmpeg puts FLAC in the Ogg container.
        cmd.args(["-c:a", "vorbis", "-strict", "experimental", "-ac", "2"]);
    }
    for (k, v) in tags {
        cmd.arg("-metadata").arg(format!("{k}={v}"));
    }
    let done = cmd.arg(out).status().expect("ffmpeg runs");
    assert!(done.success(), "ffmpeg could not write {}", out.display());
}
