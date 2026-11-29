//! The HTTP server.
//!
//! - `GET /api/v1/ir`: the last [`HISTORY_LEN`] presses, newest first, in
//!   the shape `rooms/basement` served.
//! - `GET /api/v1/status`: the board: version, uptime, MQTT, counters.
//! - `GET`/`POST /api/v1/config`: the settings file.
//! - `POST /api/v1/restart`, `GET /api/v1/log`, `POST /api/v1/ota`.
//! - Anything else: the pages under `/WWW`.

use alloc::string::String;

use embassy_net::Stack;
use embassy_time::{Duration, Instant};
use picoserve::Router;
use picoserve::extract::Json as JsonBody;
use picoserve::response::{IntoResponse, Json, StatusCode};
use picoserve::routing::{get, post, post_service};
use rpi_kickstart::config::{MqttSettings, SyslogSettings, unspanned};
use rpi_kickstart::console::Level;
use rpi_kickstart::site::Site;
use rpi_kickstart::{ota, web};
use rpi_loader_ota::Format;
use serde::{Deserialize, Serialize, Serializer};

use crate::config;
use crate::ir::{self, HISTORY_LEN};
use crate::mqtt;
use crate::storage;

/// Web server tasks, each holding one socket. A page load is a burst of
/// four or five requests.
pub const POOL_SIZE: usize = 4;

/// The OTA bundle format: `IRHT` bundles only, so another board's update
/// (the Epson bridge's `EPSN`) is refused.
pub const OTA_FORMAT: Format = Format {
    magic: *b"IRHT",
    max_entries: 32,
};

static SERVE: web::ServeConfig = web::ServeConfig {
    server: picoserve::Config::new(picoserve::Timeouts {
        // OTA bundles are megabytes, with pauses for the card.
        read_request: Duration::from_secs(300),
        ..web::TIMEOUTS
    })
    .keep_connection_alive(),
    ..web::ServeConfig::DEFAULT
};

// `pool_size` is a literal: the task macro defines a `POOL_SIZE` of its own
// and naming ours there is a const cycle. The assertion keeps them equal.
const _: () = assert!(POOL_SIZE == 4);
#[embassy_executor::task(pool_size = 4)]
pub async fn web_task(id: usize, stack: Stack<'static>, site: &'static Site) -> ! {
    let app = Router::from_service(web::SiteFiles(site))
        .route("/api/v1/ir", get(ir_history))
        .route("/api/v1/status", get(status))
        .route("/api/v1/config", get(settings).post(save_settings))
        .route("/api/v1/restart", post(restart))
        .route("/api/v1/log", get(web::console_log))
        .route(
            "/api/v1/ota",
            post_service(
                ota::OtaUpload::new(&storage::CARD, &OTA_FORMAT, &REBOOT)
                    .max_bundle(ota::MAX_BUNDLE),
            ),
        );
    web::serve(id, stack, &app, &SERVE).await
}

/// The `GET /api/v1/ir` body.
#[derive(Serialize)]
struct IrResponse {
    commands: heapless::Vec<IrCommand, HISTORY_LEN>,
}

/// One press in [`IrResponse`].
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct IrCommand {
    /// How long ago the press's last frame arrived. Relative, because the
    /// board has no wall clock.
    age_ms: u64,
    addr: HexByte,
    cmd: HexByte,
    repeats: u32,
    /// The RCA button, or `null` for one the table doesn't cover.
    command: Option<&'static str>,
    /// What Home Assistant saw it as.
    event_type: &'static str,
}

/// A byte as the JSON string `"0x1a"`: an opaque NEC code to be read off
/// and matched against a remote's table, not a quantity.
struct HexByte(u8);

impl Serialize for HexByte {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut text = heapless::String::<4>::new();
        let _ = core::fmt::Write::write_fmt(&mut text, format_args!("0x{:02x}", self.0));
        serializer.serialize_str(&text)
    }
}

async fn ir_history() -> impl IntoResponse {
    let history = ir::snapshot();
    let now_us = Instant::now().as_micros();
    let commands = history
        .entries()
        .iter()
        .map(|entry| IrCommand {
            age_ms: now_us.saturating_sub(entry.at_us) / 1000,
            addr: HexByte(entry.addr),
            cmd: HexByte(entry.cmd),
            repeats: entry.repeats,
            command: entry.button.map(|b| b.as_str()),
            event_type: entry
                .button
                .map(|b| b.event_type())
                .unwrap_or(ir_remote::UNKNOWN),
        })
        .collect();
    Json(IrResponse { commands })
}

#[derive(Serialize)]
struct BoardStatus {
    version: &'static str,
    uptime_seconds: u64,
    hostname: &'static str,
    mqtt_configured: bool,
    mqtt_connected: bool,
    events_published: u32,
    events_dropped: u32,
    ir_overflows: u32,
    hold_repeat_every: u16,
}

/// What the board is running on, which after a save differs from
/// `/api/v1/config` until the restart.
async fn status() -> impl IntoResponse {
    let running = crate::running();
    Json(BoardStatus {
        version: crate::VERSION,
        uptime_seconds: Instant::now().as_secs(),
        hostname: running.hostname,
        mqtt_configured: running.mqtt.is_some(),
        mqtt_connected: mqtt::connected(),
        events_published: mqtt::published(),
        events_dropped: mqtt::dropped(),
        ir_overflows: ir::overflows(),
        hold_repeat_every: running.ir.hold_repeat_every,
    })
}

#[derive(Serialize)]
struct SettingsView {
    hostname: String,
    mqtt_host: String,
    mqtt_port: String,
    mqtt_discovery_prefix: String,
    mqtt_device_name: String,
    syslog_host: String,
    syslog_port: String,
    syslog_level: String,
    ir_hold_repeat_every: String,
}

async fn settings() -> impl IntoResponse {
    let view = config::current().map(|config| SettingsView {
        hostname: String::from(config.hostname),
        mqtt_host: config
            .mqtt
            .map(|m| String::from(m.host))
            .unwrap_or_default(),
        mqtt_port: config
            .mqtt
            .map(|m| alloc::format!("{}", m.port))
            .unwrap_or_default(),
        mqtt_discovery_prefix: config
            .mqtt
            .map(|m| String::from(m.discovery_prefix))
            .unwrap_or_default(),
        mqtt_device_name: config
            .mqtt
            .and_then(|m| m.device_name)
            .map(String::from)
            .unwrap_or_default(),
        syslog_host: config
            .syslog
            .map(|s| String::from(s.host))
            .unwrap_or_default(),
        syslog_port: config
            .syslog
            .map(|s| alloc::format!("{}", s.port))
            .unwrap_or_default(),
        syslog_level: config
            .syslog
            .map(|s| String::from(level_name(s.level)))
            .unwrap_or_default(),
        ir_hold_repeat_every: alloc::format!("{}", config.ir.hold_repeat_every),
    });
    let status = if view.is_some() {
        StatusCode::OK
    } else {
        StatusCode::new(503)
    };
    Json(view).into_response().with_status_code(status)
}

#[derive(Deserialize)]
struct SettingsForm {
    #[serde(default)]
    hostname: heapless::String<70>,
    #[serde(default)]
    mqtt_host: heapless::String<128>,
    #[serde(default)]
    mqtt_port: heapless::String<8>,
    #[serde(default)]
    mqtt_discovery_prefix: heapless::String<128>,
    #[serde(default)]
    mqtt_device_name: heapless::String<256>,
    #[serde(default)]
    syslog_host: heapless::String<128>,
    #[serde(default)]
    syslog_port: heapless::String<8>,
    #[serde(default)]
    syslog_level: heapless::String<16>,
    #[serde(default)]
    ir_hold_repeat_every: heapless::String<8>,
}

/// The `[syslog]` table's name for `level`.
fn level_name(level: Level) -> &'static str {
    match level {
        Level::Crit => "crit",
        Level::Error => "error",
        Level::Warning => "warning",
        Level::Info => "info",
    }
}

#[derive(Serialize)]
struct SaveOutcome {
    ok: bool,
    note: String,
}

async fn save_settings(JsonBody(form): JsonBody<SettingsForm>) -> impl IntoResponse {
    let (status, outcome) = match apply_settings(&form).await {
        Ok(note) => (StatusCode::OK, SaveOutcome { ok: true, note }),
        Err(note) => (StatusCode::new(400), SaveOutcome { ok: false, note }),
    };
    if outcome.ok {
        logln!("config: saved; a restart applies it");
    } else {
        logln!("config: save refused -- {}", outcome.note);
    }
    Json(outcome).into_response().with_status_code(status)
}

async fn apply_settings(form: &SettingsForm) -> Result<String, String> {
    let Some(current) = config::current() else {
        return Err(String::from("settings are not loaded on this board"));
    };
    let host = form.mqtt_host.trim();
    let mqtt = if host.is_empty() {
        None
    } else {
        let port = match form.mqtt_port.trim() {
            "" => None,
            port => Some(unspanned(port.parse::<u16>().map_err(|_| {
                alloc::format!("MQTT port is not a number from 1 to 65535: {port:?}")
            })?)),
        };
        let prefix = form.mqtt_discovery_prefix.trim();
        let device_name = form.mqtt_device_name.trim();
        Some(MqttSettings {
            port,
            discovery_prefix: (!prefix.is_empty()).then(|| unspanned(String::from(prefix))),
            device_name: (!device_name.is_empty()).then(|| unspanned(String::from(device_name))),
            ..MqttSettings::new(host)
        })
    };
    let syslog_host = form.syslog_host.trim();
    let syslog = if syslog_host.is_empty() {
        None
    } else {
        let port = match form.syslog_port.trim() {
            "" => None,
            port => Some(unspanned(port.parse::<u16>().map_err(|_| {
                alloc::format!("syslog port is not a number from 1 to 65535: {port:?}")
            })?)),
        };
        let level = form.syslog_level.trim();
        Some(SyslogSettings {
            port,
            level: (!level.is_empty()).then(|| unspanned(String::from(level))),
            ..SyslogSettings::new(syslog_host)
        })
    };
    let hold_repeat_every = match form.ir_hold_repeat_every.trim() {
        "" => None,
        every => Some(unspanned(every.parse::<u16>().map_err(|_| {
            alloc::format!("hold repeat is not a whole number from 1 to 100: {every:?}")
        })?)),
    };
    let hostname = match form.hostname.trim() {
        "" => current.hostname,
        name => name,
    };
    let file = config::File {
        hostname: Some(unspanned(String::from(hostname))),
        mqtt,
        syslog,
        ir: hold_repeat_every.map(|every| config::IrTable {
            hold_repeat_every: Some(every),
        }),
    };
    match storage::CARD
        .with(|volume| config::save(volume, &file))
        .await
    {
        Some(Ok(saved)) => config::install(saved),
        Some(Err(e)) => return Err(e.note()),
        None => return Err(config::SaveError::NoCard.note()),
    }
    Ok(String::from(
        "Saved to the card. Restart the board to apply it.",
    ))
}

async fn restart() -> impl IntoResponse {
    logln!("restart: asked for over HTTP");
    REBOOT.request(rpi_loader_ota::Report::default());
    Json(SaveOutcome {
        ok: true,
        note: String::from("Restarting. This page goes quiet for about half a minute."),
    })
}

static REBOOT: ota::Reboot = ota::Reboot::new();

/// Reboots when OTA or the restart route asks.
#[embassy_executor::task]
pub async fn reboot_task() -> ! {
    REBOOT.wait().await;
    rpi_hal::power::reboot()
}
