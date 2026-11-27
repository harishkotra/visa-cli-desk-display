use std::{
    sync::mpsc::{self, SyncSender},
    thread,
};

use anyhow::Result;
use esp_idf_hal::{
    delay::TickType,
    gpio::{AnyIOPin, Gpio15, Gpio16, Gpio7},
    i2s::{config, I2sDriver, I2S1},
};
use log::{info, warn};

use crate::backend::Action;

const STATUS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/status.pcm"));
const ACTIVITY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/activity.pcm"));
const RETRY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/retry.pcm"));

pub struct Voice(SyncSender<&'static [u8]>);

impl Voice {
    pub fn start(
        i2s: I2S1,
        clock: Gpio15,
        data: Gpio7,
        word_select: Gpio16,
    ) -> Result<Option<Self>> {
        if STATUS.is_empty() {
            return Ok(None);
        }

        let config = config::StdConfig::new(
            config::Config::default()
                .auto_clear(true)
                .dma_buffer_count(2)
                .frames_per_buffer(512),
            config::StdClkConfig::from_sample_rate_hz(16_000),
            config::StdSlotConfig::philips_slot_default(
                config::DataBitWidth::Bits16,
                config::SlotMode::Mono,
            ),
            config::StdGpioConfig::default(),
        );
        let mut speaker =
            I2sDriver::new_std_tx(i2s, &config, clock, data, AnyIOPin::none(), word_select)?;
        speaker.tx_enable()?;
        let (tx, rx) = mpsc::sync_channel::<&'static [u8]>(1);
        thread::Builder::new()
            .name("voice".to_owned())
            .stack_size(4096)
            .spawn(move || {
                let timeout = TickType::new_millis(300).0;
                while let Ok(mut clip) = rx.recv() {
                    while !clip.is_empty() {
                        match speaker.write(clip, timeout) {
                            Ok(0) => {
                                warn!("Voice playback stalled");
                                break;
                            }
                            Ok(written) => clip = &clip[written..],
                            Err(error) => {
                                warn!("Voice playback failed: {error}");
                                break;
                            }
                        }
                    }
                }
            })?;
        info!("DIY speaker initialized");
        Ok(Some(Self(tx)))
    }

    pub fn prompt(&self, action: Option<Action>) {
        let clip = match action {
            Some(Action::Status) => STATUS,
            Some(Action::Activity) => ACTIVITY,
            None => RETRY,
        };
        let _ = self.0.try_send(clip);
    }
}
