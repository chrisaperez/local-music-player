//! The cpal stream on the default output device.
//!
//! cpal's CoreAudio stream on the default device moves to a new default device
//! by itself and reports it. The engine then rebuilds the stream, so that the
//! sample rate and channel count match the new device.

use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::Sender;
use mp_core::AudioError;

use crate::engine::Command;
use crate::ring::{Controls, Feeder, ring};

pub struct Output {
    stream: cpal::Stream,
    pub feeder: Feeder,
    pub sample_rate: u32,
    pub channels: usize,
}

fn device_error(error: impl std::fmt::Display) -> AudioError {
    AudioError::Device(error.to_string())
}

impl Output {
    /// Opens the default device. The stream starts out stopped. Device events
    /// are sent to `commands`.
    pub fn open(controls: Arc<Controls>, commands: Sender<Command>) -> Result<Self, AudioError> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or_else(|| AudioError::Device("no output device".into()))?;
        let config = device.default_output_config().map_err(device_error)?;
        let sample_rate = config.sample_rate();
        let channels = usize::from(config.channels());
        let (feeder, mut renderer) = ring(sample_rate, channels, controls);

        let stream = device
            .build_output_stream(
                config.config(),
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| renderer.render(data),
                move |error: cpal::Error| {
                    // Xruns arrive on the realtime thread: do nothing for them.
                    let command = match error.kind() {
                        cpal::ErrorKind::DeviceChanged => Command::DeviceChanged,
                        cpal::ErrorKind::DeviceNotAvailable
                        | cpal::ErrorKind::StreamInvalidated => Command::DeviceLost,
                        _ => return,
                    };
                    let _ = commands.send(command);
                },
                None,
            )
            .map_err(device_error)?;

        Ok(Self {
            stream,
            feeder,
            sample_rate,
            channels,
        })
    }

    pub fn start(&self) -> Result<(), AudioError> {
        self.stream.play().map_err(device_error)
    }

    pub fn stop(&self) {
        // A device that is gone cannot be stopped; the rebuild deals with it.
        let _ = self.stream.pause();
    }
}
