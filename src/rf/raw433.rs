//! The original low-cost transmitter: a 433 MHz ASK/OOK module (with a
//! 433.42 MHz resonator) keyed directly by the TX GPIO.

use anyhow::Result;

use super::Transmitter;
use crate::gpio::WaveOutput;
use crate::rts::frame_to_pulses;

pub struct Raw433Transmitter {
    output: Box<dyn WaveOutput>,
}

impl Raw433Transmitter {
    pub fn new(output: Box<dyn WaveOutput>) -> Self {
        Self { output }
    }
}

impl Transmitter for Raw433Transmitter {
    fn prepare(&mut self) -> Result<()> {
        self.output.prepare()
    }

    fn set_idle_low(&mut self) -> Result<()> {
        self.output.set_idle_low()
    }

    fn transmit(&mut self, frame: &[u8; 7], repetition: u32) -> Result<()> {
        self.output.send(&frame_to_pulses(frame, repetition))
    }
}
