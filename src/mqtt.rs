//! Home Assistant, over MQTT 5 with discovery.
//!
//! The session itself (connecting with a will, a retained `online`,
//! re-announcing when Home Assistant restarts, keep-alive, reconnecting) is
//! [`rpi_kickstart::mqtt`]'s, shared with the Epson bridge. This is what is
//! particular to this board: one MQTT `event` entity, and the button presses
//! published to it.
//!
//! # Topics
//!
//! | Topic | Retained | Payload |
//! |---|---|---|
//! | `ir/<hostname>/status` | yes, also the will | `online` / `offline` |
//! | `ir/<hostname>/event` | no | `{"event_type":"volume_up","repeat":3}` ([`ir_remote::Event`]) |
//! | `<prefix>/event/ir-<mac>/remote/config` | yes | discovery |
//!
//! The board reports which button was pressed and decides nothing else:
//! what a press does is Home Assistant's business.
//!
//! # Presses are not queued
//!
//! A press is published now or never. While the session is down, [`offer`]
//! drops it and counts it, and anything still waiting when the session goes
//! down or comes up is dropped too, so a power press from a minute ago
//! cannot fire when the connection comes back. Nothing here ever makes the
//! IR side wait.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicU32, Ordering};

use embassy_net::Stack;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Instant};
use ir_remote::{EVENT_TYPES, Event};
use rpi_kickstart::mqtt::{self, Board, Device, Json, Message, MqttConfig, Topics};

/// The device's name in Home Assistant when `[mqtt] device_name` is not set.
pub const DEFAULT_DEVICE_NAME: &str = "IR receiver";

/// A press older than this when its turn to publish comes is dropped: it
/// waited behind a stalled connection, and acting on it late is worse than
/// not acting on it.
const MAX_EVENT_AGE: Duration = Duration::from_secs(1);
/// Presses waiting for the MQTT task. A held volume button makes about three
/// a second, so this only fills if the connection has stalled.
const EVENT_QUEUE: usize = 8;

static PUBLISHED: AtomicU32 = AtomicU32::new(0);
static DROPPED: AtomicU32 = AtomicU32::new(0);

struct Pending {
    event: Event,
    at: Instant,
}

static EVENTS: Channel<CriticalSectionRawMutex, Pending, EVENT_QUEUE> = Channel::new();

/// Whether the session is up, for the status page.
pub fn connected() -> bool {
    mqtt::connected()
}

/// Button presses handed to the session since boot.
pub fn published() -> u32 {
    PUBLISHED.load(Ordering::Relaxed)
}

/// Button presses dropped since boot: offered while the session was down
/// (or with no `[mqtt]` table), or too old by the time they could be sent.
pub fn dropped() -> u32 {
    DROPPED.load(Ordering::Relaxed)
}

/// Hands a press to the MQTT task, or drops it (and counts it) if there is
/// no session to send it on. Never waits.
pub fn offer(event: Event) {
    if !connected()
        || EVENTS
            .try_send(Pending {
                event,
                at: Instant::now(),
            })
            .is_err()
    {
        DROPPED.fetch_add(1, Ordering::Relaxed);
    }
}

/// Drops everything waiting, counting it.
fn discard_waiting() {
    while EVENTS.try_receive().is_ok() {
        DROPPED.fetch_add(1, Ordering::Relaxed);
    }
}

/// This board, as the session sees it.
struct Remote {
    event_topic: String,
    device_name: &'static str,
}

impl Board for Remote {
    fn discovery(&mut self, topics: &Topics) -> Vec<Message> {
        let mut event_types = String::new();
        for (i, name) in EVENT_TYPES.iter().enumerate() {
            if i > 0 {
                event_types.push(',');
            }
            let _ = write!(event_types, "{}", Json(name));
        }
        let fields = format!(
            r#""name":"Remote","icon":"mdi:remote","state_topic":{},"event_types":[{event_types}],"device_class":"button""#,
            Json(&self.event_topic),
        );
        let device = Device {
            name: self.device_name,
            model: "Raspberry Pi IR HAT on a Pi 3B+",
            sw_version: crate::VERSION,
            ..Device::DEFAULT
        };
        alloc::vec![topics.entity("event", "remote", &fields, &device)]
    }

    // Only presses offered after `online` and discovery went out are worth
    // sending; anything older belongs to a connection that no longer exists.
    fn on_connect(&mut self) {
        discard_waiting();
    }

    fn on_disconnect(&mut self) {
        discard_waiting();
    }

    async fn next(&mut self) -> Message {
        loop {
            // `receive` is cancel-safe, and nothing after it awaits.
            let pending = EVENTS.receive().await;
            if Instant::now().saturating_duration_since(pending.at) > MAX_EVENT_AGE {
                DROPPED.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            PUBLISHED.fetch_add(1, Ordering::Relaxed);
            return Message::new(self.event_topic.clone(), format!("{}", pending.event));
        }
    }
}

#[embassy_executor::task]
pub async fn mqtt_task(
    stack: Stack<'static>,
    config: MqttConfig<'static>,
    hostname: &'static str,
    mac: [u8; 6],
) -> ! {
    let topics = Topics::new("ir", hostname, mac, &config);
    let mut remote = Remote {
        event_topic: topics.topic("event"),
        device_name: config.device_name.unwrap_or(DEFAULT_DEVICE_NAME),
    };
    mqtt::run(stack, &config, &topics, &mut remote).await
}
