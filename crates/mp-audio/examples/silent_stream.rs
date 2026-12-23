//! Opens the default output device and plays 200 ms of silence, fed through an
//! rtrb ring buffer. `cargo run -p mp-audio --example silent_stream`

use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no output device")?;
    let config = device.default_output_config()?;
    println!("{}: {config:?}", device.description()?.name());

    let (mut producer, mut consumer) = rtrb::RingBuffer::<f32>::new(1 << 16);
    while producer.push(0.0).is_ok() {}

    let stream = device.build_output_stream(
        config.config(),
        move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
            for sample in data {
                *sample = consumer.pop().unwrap_or(0.0);
            }
        },
        |error| eprintln!("{error}"),
        None,
    )?;
    stream.play()?;
    std::thread::sleep(Duration::from_millis(200));
    println!("ok");
    Ok(())
}
