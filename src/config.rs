//! `ir.toml`, the board's settings file on the SD card.
//!
//! Read once at boot, and rewritten whole by the settings page. A value that
//! is wrong is reported with its line and column and the whole file falls
//! back to defaults, so a typo costs the MQTT connection, not the board: the
//! web page and the IR decode run either way.

use alloc::string::String;
use core::cell::RefCell;

use critical_section::Mutex;
use rpi_kickstart::config::{
    self as settings, At, Invalid, MqttSettings, Problem, Spanned, SyslogSettings, value,
};
use rpi_kickstart::mqtt::MqttConfig;
use rpi_kickstart::syslog::SyslogConfig;

use crate::storage::Volume;

/// The settings file's name at the root of the card.
pub const CONFIG_FILE: &str = "ir.toml";

/// Larger than any real settings file, and small enough that a corrupt one
/// is refused rather than read into the heap.
pub const TEXT_MAX: usize = 16 * 1024;

/// The host name used when the file names none: `basement-ir.local` over
/// mDNS, and the name in the DHCP lease.
pub const DEFAULT_HOSTNAME: &str = "basement-ir";

static CURRENT: Mutex<RefCell<Option<Config<'static>>>> = Mutex::new(RefCell::new(None));

/// Makes `config` the one [`current`] returns. Called at boot and after a
/// save; a save does not change what the running board is doing, which
/// takes a restart.
pub fn install(config: Config<'static>) {
    critical_section::with(|cs| {
        CURRENT.borrow_ref_mut(cs).replace(config);
    });
}

/// The settings on the card, as last read or saved. `None` until boot has
/// read them.
pub fn current() -> Option<Config<'static>> {
    critical_section::with(|cs| *CURRENT.borrow_ref(cs))
}

/// The checked settings.
#[derive(Clone, Copy)]
pub struct Config<'a> {
    pub hostname: &'a str,
    pub mqtt: Option<MqttConfig<'a>>,
    pub syslog: Option<SyslogConfig<'a>>,
    pub ir: Ir,
}

impl Default for Config<'_> {
    fn default() -> Self {
        Config {
            hostname: DEFAULT_HOSTNAME,
            mqtt: None,
            syslog: None,
            ir: Ir::default(),
        }
    }
}

/// How button presses are reported.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Ir {
    /// While volume is held, publish every Nth NEC repeat frame.
    pub hold_repeat_every: u16,
}

impl Ir {
    pub const MAX_HOLD_REPEAT_EVERY: u16 = 100;
}

impl Default for Ir {
    fn default() -> Self {
        Ir {
            hold_repeat_every: ir_remote::DEFAULT_HOLD_REPEAT_EVERY,
        }
    }
}

/// The file as TOML has it, before checking.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct File {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<Spanned<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// `[mqtt]`, rpi-kickstart's shared table.
    pub mqtt: Option<MqttSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// `[syslog]`, rpi-kickstart's shared table.
    pub syslog: Option<SyslogSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ir: Option<IrTable>,
}

/// `[ir]`.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct IrTable {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hold_repeat_every: Option<Spanned<u16>>,
}

impl IrTable {
    fn check(&self) -> Result<Ir, Problem> {
        let mut ir = Ir::default();
        if let Some(every) = &self.hold_repeat_every {
            ir.hold_repeat_every = match *every.as_ref() {
                n @ 1..=Ir::MAX_HOLD_REPEAT_EVERY => Ok(n),
                _ => Err(Invalid::expected("a whole number from 1 to 100")),
            }
            .at(every)?;
        }
        Ok(ir)
    }
}

/// Parses and checks the file's text.
pub fn parse(text: &[u8]) -> Result<Config<'static>, Problem> {
    let parsed = settings::parse::<File>(text)?;
    for key in &parsed.unknown {
        logln!("config: {CONFIG_FILE}: unknown key `{key}`, ignored");
    }
    check(&parsed.settings)
}

fn check(file: &File) -> Result<Config<'static>, Problem> {
    let mut config = Config::default();
    if let Some(name) = &file.hostname {
        config.hostname = leak(value::label(name.as_ref()).at(name)?);
    }
    if let Some(mqtt) = &file.mqtt {
        config.mqtt = Some(mqtt.check()?.leak());
    }
    if let Some(syslog) = &file.syslog {
        config.syslog = Some(syslog.check()?.leak());
    }
    if let Some(ir) = &file.ir {
        config.ir = ir.check()?;
    }
    Ok(config)
}

/// Settings live for the life of the program; a save leaks one more copy,
/// which at a few dozen bytes per save is not worth a lifetime parameter.
fn leak(value: &str) -> &'static str {
    String::from(value).leak()
}

/// `problem` located in `text`, for the console.
pub fn reason<'a>(problem: &'a Problem, text: &'a [u8]) -> impl core::fmt::Display + 'a {
    problem.report(CONFIG_FILE, text)
}

/// Why a save did not happen.
#[derive(Debug)]
pub enum SaveError {
    Invalid(String),
    Card(String),
    NoCard,
}

impl SaveError {
    /// One sentence for the settings page.
    pub fn note(&self) -> String {
        match self {
            SaveError::Invalid(reason) => reason.clone(),
            SaveError::Card(reason) => alloc::format!("the settings were not saved: {reason}"),
            SaveError::NoCard => String::from("this board has no card mounted"),
        }
    }
}

/// Checks `file` by rendering and re-parsing it, then writes it to the card.
/// Nothing reaches the card that would not load at the next boot.
pub fn save(volume: &mut Volume<'static>, file: &File) -> Result<Config<'static>, SaveError> {
    let text = settings::render(file).map_err(|e| SaveError::Card(alloc::format!("{e}")))?;
    let config = parse(text.as_bytes()).map_err(|problem| {
        SaveError::Invalid(alloc::format!("{}", reason(&problem, text.as_bytes())))
    })?;
    settings::save(volume, CONFIG_FILE, file)
        .map_err(|e| SaveError::Card(alloc::format!("{e}")))?;
    Ok(config)
}
