//! Cover textures. Decoded on a loader thread, kept in an LRU cache of about
//! 64 MB. [`Art::get`] never blocks.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use egui::{ColorImage, TextureHandle, TextureId, TextureOptions};
use mp_library::thumbs;

const BUDGET: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArtSize {
    /// Up to 38 pt: the 76 px thumbnail.
    Row,
    /// Cards: the 336 px thumbnail.
    Card,
    /// Decoded from the full cover and scaled down to this many pixels, for
    /// covers shown larger than a card.
    Full(u32),
}

type Key = (PathBuf, ArtSize);

struct Entry {
    /// `None` while loading, or when the file cannot be decoded.
    texture: Option<TextureHandle>,
    bytes: usize,
    used: u64,
    /// The library generation it was loaded under.
    generation: u64,
    loading: bool,
}

pub struct Art {
    entries: HashMap<Key, Entry>,
    requests: Sender<Key>,
    loaded: Receiver<(Key, Option<TextureHandle>)>,
    bytes: usize,
    frame: u64,
    generation: u64,
    pending: usize,
}

impl Art {
    pub fn new(ctx: egui::Context, data_dir: PathBuf) -> Self {
        let (requests, queue) = channel::<Key>();
        let (done, loaded) = channel();
        let spawned = std::thread::Builder::new()
            .name("art-loader".into())
            .spawn(move || load_loop(&ctx, &data_dir, &queue, &done));
        if let Err(error) = spawned {
            eprintln!("[art] no loader thread: {error}");
        }
        Self {
            entries: HashMap::new(),
            requests,
            loaded,
            bytes: 0,
            frame: 0,
            generation: 0,
            pending: 0,
        }
    }

    /// The texture of `art_path`, or `None` while it loads or if it cannot be
    /// read (draw the placeholder). Textures are square.
    pub fn get(&mut self, art_path: &Path, size: ArtSize) -> Option<TextureId> {
        let key = (art_path.to_path_buf(), size);
        let (frame, generation) = (self.frame, self.generation);
        let entry = self.entries.entry(key.clone()).or_insert(Entry {
            texture: None,
            bytes: 0,
            used: frame,
            generation: generation.wrapping_sub(1),
            loading: false,
        });
        entry.used = frame;
        let stale = entry.generation != generation;
        if stale && !entry.loading && self.requests.send(key).is_ok() {
            entry.loading = true;
            entry.generation = generation;
            self.pending += 1;
        }
        entry.texture.as_ref().map(TextureHandle::id)
    }

    /// Call once a frame, before drawing.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        while let Ok((key, texture)) = self.loaded.try_recv() {
            self.pending = self.pending.saturating_sub(1);
            let Some(entry) = self.entries.get_mut(&key) else {
                continue;
            };
            let bytes = texture.as_ref().map_or(0, |t| t.byte_size());
            self.bytes = self.bytes - entry.bytes + bytes;
            entry.bytes = bytes;
            entry.texture = texture;
            entry.loading = false;
        }
        self.evict();
    }

    /// The library changed: a folder image may have new contents under the old
    /// name. Old textures stay on screen until the new ones arrive.
    pub fn invalidate(&mut self) {
        self.generation += 1;
    }

    /// Requests still being decoded.
    pub fn pending(&self) -> usize {
        self.pending
    }

    fn evict(&mut self) {
        if self.bytes <= BUDGET {
            return;
        }
        let mut old: Vec<(u64, Key)> = self
            .entries
            .iter()
            .filter(|(_, e)| !e.loading && e.used + 1 < self.frame)
            .map(|(k, e)| (e.used, k.clone()))
            .collect();
        old.sort_by_key(|e| e.0);
        for (_, key) in old {
            if self.bytes <= BUDGET / 8 * 7 {
                break;
            }
            if let Some(entry) = self.entries.remove(&key) {
                self.bytes -= entry.bytes;
            }
        }
    }
}

fn load_loop(
    ctx: &egui::Context,
    data_dir: &Path,
    queue: &Receiver<Key>,
    done: &Sender<(Key, Option<TextureHandle>)>,
) {
    let mut waiting: Vec<Key> = Vec::new();
    loop {
        if waiting.is_empty() {
            match queue.recv() {
                Ok(key) => waiting.push(key),
                Err(_) => return,
            }
        }
        // Newest first, so that what is on screen now comes before what was
        // scrolled past.
        waiting.extend(queue.try_iter());
        let Some(key) = waiting.pop() else { continue };
        let texture = decode(data_dir, &key.0, key.1).map(|image| {
            let name = key.0.to_string_lossy().into_owned();
            ctx.load_texture(name, image, TextureOptions::LINEAR)
        });
        if done.send((key, texture)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn decode(data_dir: &Path, art: &Path, size: ArtSize) -> Option<ColorImage> {
    let image = match size {
        ArtSize::Row | ArtSize::Card => {
            let px = if size == ArtSize::Row {
                thumbs::ROW_SIZE
            } else {
                thumbs::CARD_SIZE
            };
            let thumb = thumbs::thumbnail_path(data_dir, art, px);
            if !thumb.exists() {
                thumbs::ensure(data_dir, art).ok()?;
            }
            open(&thumb)?
        }
        ArtSize::Full(px) => {
            let image = open(art)?;
            let side = image.width().min(image.height());
            let square = image.crop_imm(
                (image.width() - side) / 2,
                (image.height() - side) / 2,
                side,
                side,
            );
            if side > px {
                square.thumbnail_exact(px, px)
            } else {
                square
            }
        }
    };
    let rgba = image.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

fn open(path: &Path) -> Option<image::DynamicImage> {
    image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()
}
