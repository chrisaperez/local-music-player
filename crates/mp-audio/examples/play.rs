//! Headless playback check, quiet by default.
//! `cargo run -p mp-audio --example play -- <file> [--for s] [--seek s]
//! [--volume g] [--normalize]`

use std::path::PathBuf;

use mp_audio::{PlayOptions, play_file};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut options = PlayOptions::default();
    let mut path = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || -> Result<f64, Box<dyn std::error::Error>> {
            Ok(args.next().ok_or("a number is missing")?.parse()?)
        };
        match arg.as_str() {
            "--for" => options.seconds = number()?,
            "--seek" => options.seek = Some(number()?),
            "--volume" => options.volume = number()? as f32,
            "--normalize" => options.normalize = true,
            _ => path = Some(PathBuf::from(arg)),
        }
    }
    let path = path.ok_or("usage: play <file> [--for s] [--seek s] [--volume g] [--normalize]")?;
    println!("{:?}", play_file(&path, &options)?);
    Ok(())
}
