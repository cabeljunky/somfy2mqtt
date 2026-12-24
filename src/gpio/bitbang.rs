//! Bit-banged SPI mode 0 on plain GPIO reads and writes, used to configure
//! the receiver's CC1101 on the Pi 5 (locally or through rgpiod). Speed is
//! irrelevant — the CC1101 is configured once at start-up — so a software
//! half-clock of ~10 µs (~50 kHz) is plenty.

use std::time::{Duration, Instant};

use anyhow::Result;

use super::SpiPins;

const HALF_CLOCK: Duration = Duration::from_micros(10);

pub trait PinIo {
    fn write(&mut self, gpio: u32, level: u8) -> Result<()>;
    fn read(&mut self, gpio: u32) -> Result<u8>;
}

pub fn xfer(io: &mut dyn PinIo, pins: &SpiPins, data: &[u8]) -> Result<Vec<u8>> {
    io.write(pins.csn, 0)?;
    // The CC1101 drives SO low once its crystal is stable; wait briefly.
    let deadline = Instant::now() + Duration::from_millis(10);
    while io.read(pins.miso)? != 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_micros(100));
    }
    let mut rx = Vec::with_capacity(data.len());
    for &byte in data {
        let mut value = 0u8;
        for bit in (0..8).rev() {
            io.write(pins.mosi, (byte >> bit) & 1)?;
            std::thread::sleep(HALF_CLOCK);
            io.write(pins.sck, 1)?;
            value = (value << 1) | (io.read(pins.miso)? & 1);
            std::thread::sleep(HALF_CLOCK);
            io.write(pins.sck, 0)?;
        }
        rx.push(value);
    }
    io.write(pins.csn, 1)?;
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake SPI slave that echoes the previous byte, MSB first.
    struct Loopback {
        pins: SpiPins,
        mosi: u8,
        shift_in: u8,
        shift_out: u8,
        bits: u8,
        sck: u8,
    }

    impl PinIo for Loopback {
        fn write(&mut self, gpio: u32, level: u8) -> Result<()> {
            if gpio == self.pins.mosi {
                self.mosi = level;
            } else if gpio == self.pins.sck {
                if level == 0 && self.sck == 1 {
                    // falling edge: next output bit
                    self.shift_out <<= 1;
                    if self.bits == 8 {
                        self.shift_out = self.shift_in;
                        self.bits = 0;
                    }
                }
                if level == 1 && self.sck == 0 {
                    self.shift_in = (self.shift_in << 1) | self.mosi;
                    self.bits += 1;
                }
                self.sck = level;
            }
            Ok(())
        }

        fn read(&mut self, gpio: u32) -> Result<u8> {
            if gpio == self.pins.miso && self.sck == 1 {
                // sampled right after the rising edge: current MSB
                return Ok((self.shift_out >> 7) & 1);
            }
            Ok(0)
        }
    }

    #[test]
    fn shifts_msb_first() {
        let pins = SpiPins { sck: 1, mosi: 2, miso: 3, csn: 4 };
        let mut dev = Loopback { pins, mosi: 0, shift_in: 0, shift_out: 0, bits: 0, sck: 0 };
        let rx = xfer(&mut dev, &pins, &[0xA5, 0x3C, 0x00]).unwrap();
        assert_eq!(rx, vec![0x00, 0xA5, 0x3C]);
    }
}
