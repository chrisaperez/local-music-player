//! Roboto Slab at the CSS weights (it is a variable font, egui sets the `wght`
//! axis), the system fallbacks for CJK and symbols, and the two theme fonts.
//! System files are memory-mapped, so only the pages that are used count.

use std::collections::BTreeMap;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::sync::{Arc, OnceLock};

use egui::epaint::text::{FontData, FontDefinitions, FontTweak, VariationCoords};
use egui::{FontFamily, FontId};

use crate::theme::Skin;

static SLAB: &[u8] = include_bytes!("../../../assets/fonts/RobotoSlab.ttf");

const WEIGHTS: [(u16, &str); 5] = [
    (400, "w400"),
    (500, "w500"),
    (600, "w600"),
    (700, "w700"),
    (800, "w800"),
];

/// The app font at a CSS weight (400, 500, 600, 700 or 800) and pixel size.
pub fn font(weight: u16, size: f32) -> FontId {
    let name = WEIGHTS
        .iter()
        .find(|w| w.0 >= weight)
        .map_or("w800", |w| w.1);
    FontId::new(size, family(name))
}

fn family(name: &'static str) -> FontFamily {
    static NAMES: OnceLock<[FontFamily; 5]> = OnceLock::new();
    let all = NAMES.get_or_init(|| WEIGHTS.map(|w| FontFamily::Name(w.1.into())));
    let i = WEIGHTS.iter().position(|w| w.1 == name).unwrap_or(0);
    all[i].clone()
}

/// Maps a file for the life of the process.
fn map(path: &str) -> Option<&'static [u8]> {
    let file = File::open(path).ok()?;
    let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    if len == 0 {
        return None;
    }
    // SAFETY: a private read-only mapping of an open file, never unmapped. The
    // files are system fonts, which the system does not rewrite in place.
    unsafe {
        let ptr = libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ,
            libc::MAP_PRIVATE,
            file.as_raw_fd(),
            0,
        );
        (ptr != libc::MAP_FAILED).then(|| std::slice::from_raw_parts(ptr.cast::<u8>(), len))
    }
}

fn mapped(path: &'static str) -> Option<&'static [u8]> {
    type Cache = BTreeMap<&'static str, Option<&'static [u8]>>;
    static CACHE: OnceLock<std::sync::Mutex<Cache>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let mut cache = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *cache.entry(path).or_insert_with(|| map(path))
}

const FALLBACKS: [&str; 4] = [
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
    "/System/Library/Fonts/AppleSDGothicNeo.ttc",
    "/System/Library/Fonts/CJKSymbolsFallback.ttc",
    "/System/Library/Fonts/Apple Symbols.ttf",
];

pub fn install(ctx: &egui::Context, skin: Skin) {
    let mut defs = FontDefinitions::default();
    let emoji = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();

    let mut tail = Vec::new();
    for path in FALLBACKS {
        if let Some(bytes) = mapped(path) {
            defs.font_data
                .insert(path.to_string(), Arc::new(FontData::from_static(bytes)));
            tail.push(path.to_string());
        }
    }
    tail.extend(emoji);

    // Paths are shown in monospace and may hold CJK names.
    defs.families
        .entry(FontFamily::Monospace)
        .or_default()
        .extend(tail.iter().cloned());

    for (weight, name) in WEIGHTS {
        let theme_font = match skin {
            Skin::Normal => None,
            Skin::Frutiger if weight < 600 => {
                Some("/System/Library/Fonts/Supplemental/Trebuchet MS.ttf")
            }
            Skin::Frutiger => Some("/System/Library/Fonts/Supplemental/Trebuchet MS Bold.ttf"),
            Skin::Cyberpunk if weight < 600 => {
                Some("/System/Library/Fonts/Supplemental/Courier New.ttf")
            }
            Skin::Cyberpunk => Some("/System/Library/Fonts/Supplemental/Courier New Bold.ttf"),
        };
        let mut list = Vec::new();
        if let Some(path) = theme_font
            && let Some(bytes) = mapped(path)
        {
            defs.font_data
                .insert(path.to_string(), Arc::new(FontData::from_static(bytes)));
            list.push(path.to_string());
        }
        let tweak = FontTweak {
            coords: VariationCoords::new([(b"wght", f32::from(weight))]),
            ..FontTweak::default()
        };
        defs.font_data.insert(
            name.to_string(),
            Arc::new(FontData::from_static(SLAB).tweak(tweak)),
        );
        list.push(name.to_string());
        list.extend(tail.iter().cloned());
        if weight == 400 {
            defs.families.insert(FontFamily::Proportional, list.clone());
        }
        defs.families.insert(family(name), list);
    }
    ctx.set_fonts(defs);
}
