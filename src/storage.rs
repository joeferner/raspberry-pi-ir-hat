//! The SD card: mounted once at boot and kept mounted, so the settings page
//! can save and an OTA bundle can be written to it later.
//!
//! The card is on the Arasan EMMC controller (`rpi_hal::sd`), the one
//! rpi-hal's Pi 2 and 3 examples use. (SDHOST would work too; its early
//! `PowerOnFailed` here was rpi-hal's mailbox cache-line bug, not the
//! controller.)

use alloc::vec::Vec;

use embassy_time::Instant;
use rpi_hal::mailbox::Mailbox;
use rpi_hal::pac::{EMMC, GPIO};
use rpi_hal::sd::{Sd, SdBlockDevice, SdBlockDeviceError};
use rpi_hal::timer::Timer;

use crate::config;

pub type Volume<'t> = rpi_kickstart::storage::Volume<SdBlockDevice<'t>>;
pub type Error = resident_fat::Error<SdBlockDeviceError>;

/// The mounted card, shared between the settings page and OTA. Installed by
/// `main` once boot has read what it needs.
pub static CARD: rpi_kickstart::storage::Shared<SdBlockDevice<'static>> =
    // SAFETY: one static, installed once, from `main`.
    unsafe { rpi_kickstart::storage::Shared::new() };

/// Mounts the card and reads the settings file. The text is leaked: the
/// settings borrow from it for the life of the program.
pub fn load(
    gpio: &GPIO,
    emmc: EMMC,
    mailbox: &mut Mailbox,
    timer: &'static Timer,
) -> Result<(&'static [u8], Volume<'static>), Error> {
    let sd = Sd::init(gpio, emmc, mailbox, timer)
        .map_err(|e| Error::device(SdBlockDeviceError::from(e)))?;
    let started = Instant::now();
    let mut volume = rpi_kickstart::storage::mount(SdBlockDevice::new(sd, timer))?;
    logln!(
        "storage: mounted in {} ms",
        Instant::now()
            .saturating_duration_since(started)
            .as_millis()
    );

    let text: &'static [u8] = match read(&mut volume, config::CONFIG_FILE)? {
        Some(text) if text.len() > config::TEXT_MAX => {
            logln!(
                "storage: {} is {} bytes, over the {} limit -- ignored",
                config::CONFIG_FILE,
                text.len(),
                config::TEXT_MAX
            );
            &[]
        }
        Some(text) => {
            logln!("storage: {} bytes of {}", text.len(), config::CONFIG_FILE);
            Vec::leak(text)
        }
        None => {
            logln!("storage: no {} on the card", config::CONFIG_FILE);
            &[]
        }
    };
    Ok((text, volume))
}

fn read(volume: &mut Volume<'_>, path: &str) -> Result<Option<Vec<u8>>, Error> {
    let file = match volume.open(path) {
        Ok(file) => file,
        Err(resident_fat::Error::NotFound { .. }) => return Ok(None),
        Err(e) => return Err(e),
    };
    volume.read_all(&file).map(Some)
}
