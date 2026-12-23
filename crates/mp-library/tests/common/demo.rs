//! Builds a made-up library (48 tracks, 8 albums) from the bundled samples, for
//! tests, screenshots and trying the app without real files.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use lofty::config::WriteOptions;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::tag::{Accessor, ItemKey, ItemValue, Tag, TagExt, TagItem, TagType};

/// Title, artist, year, genres.
const ALBUMS: [(&str, &str, u16, &[&str]); 8] = [
    (
        "Paper Lanterns",
        "The Quiet Harbors",
        2019,
        &["Indie Pop", "Dream Pop"],
    ),
    ("Night Ferry", "Mara Vale", 2021, &["R&B", "Neo Soul"]),
    (
        "Glass Orchard",
        "Northbound Static",
        2016,
        &["Alternative Rock"],
    ),
    ("Soft Machines", "Kite Theory", 2023, &["Electronic"]),
    ("Summer Ledger", "Juno Park", 1984, &["City Pop", "Funk"]),
    ("Low Tide Radio", "The Quiet Harbors", 2022, &["Indie Pop"]),
    ("Amber Room", "Elio Brandt Trio", 2012, &["Jazz"]),
    (
        "Signal Fires",
        "Ada Winter",
        2020,
        &["Folk", "Singer-Songwriter"],
    ),
];

const TITLES: &str = "Harbor Lights,Slow Return,Porcelain,Cedar Street,Afterglow,Tin Roof,\
Meridian,Small Hours,Undertow,Marigold,Static Bloom,Long Way Down,\
Parallel,Blue Envelope,Kite String,First Frost,Satellite,Orchard Gate,\
Lantern Song,Wayfinder,Copper Sky,Halfway Home,Driftwood,Vellum,\
Night Bus,Honeycomb,Silver Line,Field Notes,Ferryman,Quiet Engine,\
Postcard,Winter Garden,Echo Park,Saltwater,Daybreak,Second Signal,\
Paper Moon,Tidal,Ember,Northern Room,Open Window,Last Train,\
Glasshouse,Verbena,Red Thread,Clockwork,Moth Light,Sundial";

/// Writes the library to `<out>/music`.
pub fn build(out: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/Music Player Samples");
    let mut sources: Vec<_> = fs::read_dir(samples)?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|e| e == "mp3"))
        .collect();
    sources.sort();
    let audio = sources
        .iter()
        .map(fs::read)
        .collect::<Result<Vec<_>, _>>()?;
    let mut titles = TITLES.split(',').enumerate();
    for (a, (album, artist, year, genres)) in ALBUMS.into_iter().enumerate() {
        let dir = out.join("music").join(artist).join(album);
        fs::create_dir_all(&dir)?;
        let art = cover((a * 47 + 10) as f32, a)?;
        for (n, (k, title)) in (1u32..).zip(titles.by_ref().take(6)) {
            let file = dir.join(format!("{n:02} {title}.mp3"));
            // Different lengths, so the durations differ.
            let bytes = &audio[k % audio.len()];
            let end = (1_200_000 + (k * 137_911) % 2_400_000).min(bytes.len());
            fs::write(&file, &bytes[..end])?;

            let mut tag = Tag::new(TagType::Id3v2);
            tag.set_title(title.into());
            tag.set_artist(artist.into());
            tag.set_album(album.into());
            tag.set_track(n);
            tag.insert_text(ItemKey::AlbumArtist, artist.into());
            tag.insert_text(ItemKey::RecordingDate, year.to_string());
            for genre in genres {
                let text = ItemValue::Text((*genre).into());
                tag.push(TagItem::new(ItemKey::Genre, text));
            }
            tag.push_picture(
                Picture::unchecked(art.clone())
                    .pic_type(PictureType::CoverFront)
                    .mime_type(MimeType::Png)
                    .build(),
            );
            tag.save_to_path(&file, WriteOptions::default())?;
        }
    }
    Ok(())
}

/// A 600 px PNG in one of four patterns.
fn cover(hue: f32, style: usize) -> image::ImageResult<Vec<u8>> {
    let image = image::RgbImage::from_fn(600, 600, |x, y| {
        let (x, y) = (x as f32, y as f32);
        let r = (x - 300.0).hypot(y - 320.0);
        let every = |v: f32, size: f32, n: u32| ((v / size) as u32).is_multiple_of(n);
        match style % 4 {
            0 if r < 170.0 => hsl(hue + 40.0, 0.8, 0.68),
            1 if every(x + y, 70.0, 3) => hsl(hue + 180.0, 0.6, 0.6),
            2 if every(r, 45.0, 2) => hsl(hue + 25.0, 0.65, 0.5),
            3 if y > 330.0 + 60.0 * (x / 70.0).sin() => hsl(hue + 200.0, 0.5, 0.28),
            _ => hsl(hue + y / 8.0, 0.55, 0.30 + 0.25 * (1.0 - y / 600.0)),
        }
    });
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png)?;
    Ok(png.into_inner())
}

fn hsl(h: f32, s: f32, l: f32) -> image::Rgb<u8> {
    let channel = |k: f32| {
        let x = (k + h / 30.0) % 12.0;
        let v = l - s * l.min(1.0 - l) * (x - 3.0).min(9.0 - x).clamp(-1.0, 1.0);
        (255.0 * v).round() as u8
    };
    image::Rgb([channel(0.0), channel(8.0), channel(4.0)])
}
