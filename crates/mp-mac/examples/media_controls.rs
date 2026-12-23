//! Creates souvlaki's media controls, publishes a stopped track and detaches.
//! `cargo run -p mp-mac --example media_controls`

use souvlaki::{MediaControls, MediaMetadata, MediaPlayback, PlatformConfig};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut controls = MediaControls::new(PlatformConfig {
        display_name: "Music Player Native",
        dbus_name: "music_player_native",
        hwnd: None,
    })?;
    controls.attach(|event| println!("{event:?}"))?;
    controls.set_metadata(MediaMetadata {
        title: Some("Probe"),
        ..MediaMetadata::default()
    })?;
    controls.set_playback(MediaPlayback::Stopped)?;
    controls.detach()?;
    println!("ok");
    Ok(())
}
