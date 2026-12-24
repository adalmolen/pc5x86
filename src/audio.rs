//! Host sound output (cpal). The emulator produces interleaved stereo
//! samples at 44.1 kHz; this module resamples them to whatever the host
//! sound device wants and keeps the latency small (see `resample.rs`).

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crate::resample::Player;
use cpal::{FromSample, SizedSample};
use std::sync::{Arc, Mutex};

const SRC_RATE: f64 = 44_100.0;

pub struct Audio {
    _stream: cpal::Stream,
    shared: Arc<Mutex<Player>>,
}

impl Audio {
    /// Open the default output device. Returns None when there is no sound.
    pub fn open() -> Option<Audio> {
        let host = cpal::default_host();
        let device = host.default_output_device()?;
        let supported = device.default_output_config().ok()?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let shared = Arc::new(Mutex::new(Player::new(SRC_RATE, config.sample_rate as f64)));
        let stream = match format {
            cpal::SampleFormat::F32 => build::<f32>(&device, &config, shared.clone()),
            cpal::SampleFormat::I16 => build::<i16>(&device, &config, shared.clone()),
            cpal::SampleFormat::U16 => build::<u16>(&device, &config, shared.clone()),
            cpal::SampleFormat::I32 => build::<i32>(&device, &config, shared.clone()),
            cpal::SampleFormat::F64 => build::<f64>(&device, &config, shared.clone()),
            cpal::SampleFormat::U8 => build::<u8>(&device, &config, shared.clone()),
            _ => None,
        }?;
        stream.play().ok()?;
        Some(Audio { _stream: stream, shared })
    }

    /// Function that queues interleaved stereo samples (44.1 kHz), for the
    /// thread that runs the machine.
    pub fn sink(&self) -> impl Fn(&[f32]) + Send + 'static {
        let shared = self.shared.clone();
        move |samples| {
            if let Ok(mut p) = shared.lock() {
                p.push(samples);
            }
        }
    }
}

fn build<T>(device: &cpal::Device, config: &cpal::StreamConfig, shared: Arc<Mutex<Player>>) -> Option<cpal::Stream>
where
    T: SizedSample + FromSample<f32> + Send + 'static,
{
    let channels = config.channels as usize;
    device
        .build_output_stream(
            config.clone(),
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                let Ok(mut p) = shared.lock() else {
                    data.iter_mut().for_each(|x| *x = <T as cpal::Sample>::EQUILIBRIUM);
                    return;
                };
                p.begin_block();
                for frame in data.chunks_mut(channels) {
                    let [l, r] = p.next_frame();
                    match frame.len() {
                        1 => frame[0] = T::from_sample((l + r) * 0.5),
                        _ => {
                            frame[0] = T::from_sample(l);
                            frame[1] = T::from_sample(r);
                            for x in frame.iter_mut().skip(2) {
                                *x = T::from_sample(0.0f32);
                            }
                        }
                    }
                }
            },
            |e| eprintln!("pc5x86: audio: {e}"),
            None,
        )
        .ok()
}
