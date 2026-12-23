//! Media keys and Now Playing through souvlaki.
//!
//! The artwork and the playback rate are written here, not by souvlaki: its
//! artwork path leaks one image per track change and wants a URL.

use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use block2::RcBlock;
use mp_core::PlayerCmd;
use mp_core::channel::Sender;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{AnyThread, MainThreadMarker, msg_send};
use objc2_app_kit::NSImage;
use objc2_foundation::{NSMutableDictionary, NSNumber, NSSize, NSString};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};

// Linked by souvlaki's build script too.
#[link(name = "MediaPlayer", kind = "framework")]
unsafe extern "C" {
    static MPMediaItemPropertyArtwork: &'static NSString;
    static MPNowPlayingInfoPropertyPlaybackRate: &'static NSString;
}

/// Seek step when the system asks to seek without saying how far (the Electron
/// app's value).
const SEEK_STEP: f64 = 10.0;

/// How far the position may drift from real time before it is republished.
const DRIFT: f64 = 1.0;

/// What is loaded right now.
#[derive(Clone, Copy, Debug)]
pub struct NowPlaying<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    /// Seconds, 0 if unknown.
    pub duration: f64,
    /// Seconds.
    pub position: f64,
    pub playing: bool,
    /// An image file. It is read only when the system asks for the picture.
    pub art_path: Option<&'a Path>,
}

#[derive(PartialEq)]
struct Track {
    title: String,
    artist: String,
    album: String,
    duration: f64,
    art_path: Option<PathBuf>,
}

struct Published {
    track: Track,
    playing: bool,
    position: f64,
    at: Instant,
}

pub struct MediaKeys {
    controls: MediaControls,
    published: Option<Published>,
    main_thread_only: PhantomData<*const ()>,
}

impl MediaKeys {
    /// Main thread only. Keep the value alive: dropping it removes the media
    /// key handlers.
    pub fn new(commands: Sender<PlayerCmd>) -> Result<Self, String> {
        MainThreadMarker::new().ok_or("must be called on the main thread")?;
        let mut controls = MediaControls::new(PlatformConfig {
            display_name: "Music Player Native",
            dbus_name: "music_player_native",
            hwnd: None,
        })
        .map_err(|error| error.to_string())?;
        controls
            .attach(move |event| {
                if let Some(command) = command_for(&event) {
                    // Fails only while quitting.
                    let _ = commands.send(command);
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            controls,
            published: None,
            main_thread_only: PhantomData,
        })
    }

    /// Publishes to Control Center and the lock screen. `None` clears it.
    /// Does nothing unless the track, the play state or the position (beyond
    /// normal playback) changed, so it can be called every frame.
    pub fn update(&mut self, now: Option<&NowPlaying<'_>>) -> Result<(), String> {
        let Some(now) = now else {
            if self.published.take().is_some() {
                self.controls
                    .set_metadata(MediaMetadata::default())
                    .and_then(|()| self.controls.set_playback(MediaPlayback::Stopped))
                    .map_err(|error| error.to_string())?;
            }
            return Ok(());
        };
        let track = Track {
            title: now.title.to_owned(),
            artist: now.artist.to_owned(),
            album: now.album.to_owned(),
            duration: finite(now.duration),
            art_path: now.art_path.map(Path::to_owned),
        };
        let position = finite(now.position);
        let same_track = self.published.as_ref().is_some_and(|p| p.track == track);
        if same_track && let Some(last) = &self.published {
            let elapsed = if last.playing {
                last.at.elapsed().as_secs_f64()
            } else {
                0.0
            };
            if last.playing == now.playing && (position - last.position - elapsed).abs() < DRIFT {
                return Ok(());
            }
        }
        if !same_track {
            self.controls
                .set_metadata(MediaMetadata {
                    title: Some(&track.title),
                    artist: Some(&track.artist),
                    album: Some(&track.album),
                    duration: (track.duration > 0.0)
                        .then(|| Duration::from_secs_f64(track.duration)),
                    cover_url: None,
                })
                .map_err(|error| error.to_string())?;
        }
        let progress = Some(MediaPosition(Duration::from_secs_f64(position)));
        self.controls
            .set_playback(if now.playing {
                MediaPlayback::Playing { progress }
            } else {
                MediaPlayback::Paused { progress }
            })
            .map_err(|error| error.to_string())?;
        let art = if same_track {
            None
        } else {
            track.art_path.as_deref()
        };
        amend_now_playing(now.playing, art);
        self.published = Some(Published {
            track,
            playing: now.playing,
            position,
            at: Instant::now(),
        });
        Ok(())
    }
}

/// Seconds that `Duration` will accept.
fn finite(seconds: f64) -> f64 {
    if seconds.is_finite() {
        seconds.clamp(0.0, 1e9)
    } else {
        0.0
    }
}

fn command_for(event: &MediaControlEvent) -> Option<PlayerCmd> {
    let signed = |direction: &SeekDirection, seconds: f64| match direction {
        SeekDirection::Forward => PlayerCmd::SeekBy(seconds),
        SeekDirection::Backward => PlayerCmd::SeekBy(-seconds),
    };
    Some(match event {
        MediaControlEvent::Play => PlayerCmd::Play,
        MediaControlEvent::Pause | MediaControlEvent::Stop => PlayerCmd::Pause,
        MediaControlEvent::Toggle => PlayerCmd::Toggle,
        MediaControlEvent::Next => PlayerCmd::Next,
        MediaControlEvent::Previous => PlayerCmd::Prev,
        MediaControlEvent::Seek(direction) => signed(direction, SEEK_STEP),
        MediaControlEvent::SeekBy(direction, by) => signed(direction, by.as_secs_f64()),
        MediaControlEvent::SetPosition(position) => PlayerCmd::Seek(position.0.as_secs_f64()),
        _ => return None,
    })
}

/// Adds the playback rate, and the artwork when `art` is given, to what
/// souvlaki published.
fn amend_now_playing(playing: bool, art: Option<&Path>) {
    let Some(center_class) = AnyClass::get(c"MPNowPlayingInfoCenter") else {
        return;
    };
    // SAFETY: the documented MPNowPlayingInfoCenter API; `nowPlayingInfo` is a
    // dictionary keyed by NSString, or nil.
    unsafe {
        let center: Retained<AnyObject> = msg_send![center_class, defaultCenter];
        let current: Option<Retained<NSMutableDictionary<NSString, AnyObject>>> =
            msg_send![&*center, nowPlayingInfo];
        let info = NSMutableDictionary::<NSString, AnyObject>::new();
        if let Some(current) = current {
            info.addEntriesFromDictionary(&current);
        }
        let rate = NSNumber::new_f64(if playing { 1.0 } else { 0.0 });
        let _: () =
            msg_send![&*info, setObject: &*rate, forKey: MPNowPlayingInfoPropertyPlaybackRate];
        if let Some(artwork) = art.and_then(artwork) {
            let _: () = msg_send![&*info, setObject: &*artwork, forKey: MPMediaItemPropertyArtwork];
        }
        let _: () = msg_send![&*center, setNowPlayingInfo: &*info];
    }
}

/// An `MPMediaItemArtwork` that loads the file when the system asks for it.
fn artwork(path: &Path) -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"MPMediaItemArtwork")?;
    let path = NSString::from_str(path.to_str()?);
    let bounds = NSSize::new(600.0, 600.0);
    let handler = RcBlock::new(move |size: NSSize| -> *mut NSImage {
        // The handler must not return nil, so an unreadable file gives an
        // empty image.
        let image = NSImage::initWithContentsOfFile(NSImage::alloc(), &path)
            .unwrap_or_else(|| NSImage::initWithSize(NSImage::alloc(), size));
        Retained::autorelease_return(image)
    });
    // SAFETY: the documented initialiser; it copies the block.
    unsafe {
        let artwork: Allocated<AnyObject> = msg_send![class, alloc];
        msg_send![artwork, initWithBoundsSize: bounds, requestHandler: &*handler]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_become_player_commands() {
        let second = Duration::from_secs(3);
        for (event, command) in [
            (MediaControlEvent::Toggle, "Toggle"),
            (MediaControlEvent::Play, "Play"),
            (MediaControlEvent::Pause, "Pause"),
            (MediaControlEvent::Next, "Next"),
            (MediaControlEvent::Previous, "Prev"),
            (
                MediaControlEvent::Seek(SeekDirection::Backward),
                "SeekBy(-10.0)",
            ),
            (
                MediaControlEvent::SeekBy(SeekDirection::Forward, second),
                "SeekBy(3.0)",
            ),
            (
                MediaControlEvent::SetPosition(MediaPosition(second)),
                "Seek(3.0)",
            ),
        ] {
            let got = command_for(&event).map(|c| format!("{c:?}"));
            assert_eq!(got.as_deref(), Some(command), "{event:?}");
        }
        assert!(command_for(&MediaControlEvent::Quit).is_none());
    }

    #[test]
    fn odd_times_never_panic() {
        for seconds in [f64::NAN, f64::INFINITY, -1.0] {
            assert_eq!(finite(seconds), 0.0);
        }
    }
}
