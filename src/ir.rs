//! IR receive: NEC decode from the HAT's receiver, a short history of what
//! arrived, and the button presses handed to MQTT.
//!
//! The Pi never sees the 38 kHz carrier: the HAT's receiver module
//! demodulates it and outputs a clean logic signal (idle high, pulled low for
//! each carrier burst). The receive pin is armed for both edges, [`on_irq`]
//! timestamps every transition with the microsecond System Timer and feeds
//! the [`infrared`] crate's NEC decoder, and completed frames land in a small
//! queue that [`drain_task`] empties. Nothing in interrupt context formats,
//! logs, or waits on the network.
//!
//! The drain task folds frames into presses and decides which are published
//! ([`ir_remote`]), records them in the history `GET /api/v1/ir` and the page
//! show, and offers each event to [`crate::mqtt::offer`], which never waits:
//! with the broker down, the press is dropped and counted.

use core::cell::RefCell;
use core::sync::atomic::{AtomicU32, Ordering};

use critical_section::Mutex;
use embassy_time::{Duration, Ticker};
use embedded_hal::digital::{InputPin, OutputPin};
use infrared::Receiver;
use infrared::protocol::Nec;
use infrared::protocol::nec::NecCommand;
use infrared::receiver::NoPin;
use ir_remote::{Button, Frame, Tracker};
use rpi_hal::gpio::{Input, Pin, Trigger};
use rpi_hal::lic::Lic;
use rpi_hal::pac;
use rpi_hal::timer::Timer;

/// GPIO the HAT's IR receiver output arrives on (`IR_IN`).
const RX_PIN: u8 = 17;
/// Polarity control for the receive path (`IR_IN_POL`). The HAT runs the
/// receiver output through a 74AC86 XOR gate with this pin as the other
/// input, so driving it low passes the signal through unchanged: idle high,
/// low for each mark, which is what the decoder is fed.
const RX_POLARITY_PIN: u8 = 25;
/// Polarity control for the transmit path (`IR_OUT_POL`), the same XOR
/// arrangement. Nothing here transmits, but the pin is driven low rather
/// than left floating so that gate has a defined input.
const TX_POLARITY_PIN: u8 = 23;

/// Timer resolution handed to `infrared`: 1 MHz means the `dt` fed to it is
/// plain microseconds, which is what [`Timer::now_micros`] counts.
const IR_FREQ_HZ: u32 = 1_000_000;

/// How many presses the history keeps.
pub const HISTORY_LEN: usize = 10;

/// How often [`drain_task`] empties the interrupt handler's queue. Fast
/// enough that [`QUEUE_LEN`] only fills if the executor is stalled.
const DRAIN_INTERVAL: Duration = Duration::from_millis(1);

/// Decoded frames waiting for the drain task.
const QUEUE_LEN: usize = 16;

/// One press in the history.
#[derive(Clone, Copy)]
pub struct Entry {
    pub addr: u8,
    pub cmd: u8,
    /// The RCA button this pair maps to, or `None` if it isn't one.
    pub button: Option<Button>,
    /// Monotonic µs of the press's most recent frame; for a held button it
    /// keeps moving until the button is let go.
    pub at_us: u64,
    /// How many frames followed the first (0 = a tap). NEC sends one about
    /// every 108 ms, so this doubles as a hold duration.
    pub repeats: u32,
}

impl Entry {
    const EMPTY: Entry = Entry {
        addr: 0,
        cmd: 0,
        button: None,
        at_us: 0,
        repeats: 0,
    };
}

/// The history, most recent first.
#[derive(Clone, Copy)]
pub struct History {
    entries: [Entry; HISTORY_LEN],
    len: usize,
}

impl History {
    const EMPTY: History = History {
        entries: [Entry::EMPTY; HISTORY_LEN],
        len: 0,
    };

    pub fn entries(&self) -> &[Entry] {
        &self.entries[..self.len]
    }

    fn record(&mut self, press: &ir_remote::Press, at_us: u64) {
        if !press.is_new()
            && let Some(newest) = self.entries[..self.len].first_mut()
        {
            newest.repeats = press.repeat;
            newest.at_us = at_us;
            return;
        }
        self.entries.copy_within(..HISTORY_LEN - 1, 1);
        self.entries[0] = Entry {
            addr: press.addr,
            cmd: press.cmd,
            button: press.button,
            at_us,
            repeats: press.repeat,
        };
        self.len = (self.len + 1).min(HISTORY_LEN);
    }
}

/// Written by [`drain_task`], read by the web routes. `critical_section`
/// rather than an async mutex because every access is a short copy.
static HISTORY: Mutex<RefCell<History>> = Mutex::new(RefCell::new(History::EMPTY));

/// Frames the interrupt handler decoded but had no room to queue.
static OVERFLOWS: AtomicU32 = AtomicU32::new(0);

/// A copy of the history, for a route to format outside the lock.
pub fn snapshot() -> History {
    critical_section::with(|cs| *HISTORY.borrow_ref(cs))
}

/// Frames lost because the queue between the interrupt and the drain task
/// was full.
pub fn overflows() -> u32 {
    OVERFLOWS.load(Ordering::Relaxed)
}

/// Bounded ring of decoded frames. When full, the newest frame is dropped
/// rather than blocking the interrupt handler.
struct Queue {
    buf: [Frame; QUEUE_LEN],
    head: usize,
    len: usize,
}

impl Queue {
    const fn new() -> Self {
        Queue {
            buf: [Frame {
                addr: 0,
                cmd: 0,
                repeat: false,
                at_us: 0,
            }; QUEUE_LEN],
            head: 0,
            len: 0,
        }
    }

    fn push(&mut self, frame: Frame) -> bool {
        if self.len == QUEUE_LEN {
            return false;
        }
        self.buf[(self.head + self.len) % QUEUE_LEN] = frame;
        self.len += 1;
        true
    }

    fn pop(&mut self) -> Option<Frame> {
        if self.len == 0 {
            return None;
        }
        let frame = self.buf[self.head];
        self.head = (self.head + 1) % QUEUE_LEN;
        self.len -= 1;
        Some(frame)
    }
}

/// Manual, no-pin NEC receiver over a `u32` microsecond clock: the handler
/// feeds edges explicitly, so `infrared` never touches a pin itself.
type IrReceiver = Receiver<Nec, NoPin, u32, NecCommand>;

struct DecoderState {
    receiver: IrReceiver,
    /// The previous edge's timestamp, for the delta the decoder needs.
    last_us: u64,
}

static DECODER: Mutex<RefCell<Option<DecoderState>>> = Mutex::new(RefCell::new(None));
static QUEUE: Mutex<RefCell<Queue>> = Mutex::new(RefCell::new(Queue::new()));

/// Drives the HAT's polarity pins low, arms the receive pin for edge
/// interrupts, and enables its line in the interrupt controller. Call once
/// during bring-up, before interrupts are enabled on the core.
pub fn init() {
    // Polarity first: the XOR gates want a defined input before the receive
    // path means anything. The handles are dropped right after; direction
    // and level are register state, not something a handle has to hold.
    let mut rx_polarity =
        Pin::<RX_POLARITY_PIN, Input>::new(unsafe { pac::GPIO::steal() }).into_output();
    let _ = rx_polarity.set_low();
    let mut tx_polarity =
        Pin::<TX_POLARITY_PIN, Input>::new(unsafe { pac::GPIO::steal() }).into_output();
    let _ = tx_polarity.set_low();

    let rx = Pin::<RX_PIN, Input>::new(unsafe { pac::GPIO::steal() }).into_input();
    rx.enable_interrupt(Trigger::AnyEdge);
    // Discard any edge latched while detection was being armed.
    rx.clear_interrupt();

    let receiver = Receiver::builder().nec().frequency(IR_FREQ_HZ).build();
    critical_section::with(|cs| {
        *DECODER.borrow_ref_mut(cs) = Some(DecoderState {
            receiver,
            last_us: 0,
        });
    });

    Lic::new(unsafe { pac::Peripherals::steal() }.LIC).enable_gpio_irq(RX_PIN);
    logln!("ir: decoding NEC on GPIO{RX_PIN}; GPIO{RX_POLARITY_PIN} and GPIO{TX_POLARITY_PIN} low");
}

/// Moves everything the interrupt handler decoded into the history and on
/// to MQTT. Spawn once.
///
/// Woken by a ticker because the handler only fills a queue: rousing the
/// executor from interrupt context would need a waker reachable from there,
/// for work that is never urgent to the millisecond.
#[embassy_executor::task]
pub async fn drain_task(hold_repeat_every: u16) -> ! {
    let mut tracker = Tracker::new();
    let mut ticker = Ticker::every(DRAIN_INTERVAL);
    loop {
        ticker.next().await;
        while let Some(frame) = critical_section::with(|cs| QUEUE.borrow_ref_mut(cs).pop()) {
            let press = tracker.frame(frame);
            critical_section::with(|cs| HISTORY.borrow_ref_mut(cs).record(&press, frame.at_us));
            if press.is_new() {
                match press.button {
                    Some(button) => logln!("ir: {}", button.as_str()),
                    None => logln!(
                        "ir: unknown addr=0x{:02x} cmd=0x{:02x}",
                        press.addr,
                        press.cmd
                    ),
                }
            }
            if let Some(event) = press.event(hold_repeat_every) {
                crate::mqtt::offer(event);
            }
        }
    }
}

/// Services a GPIO interrupt on the receive pin: timestamps the edge, feeds
/// the decoder, and queues any frame it completed.
///
/// Called from `main`'s `__irq_handler` on every interrupt; a no-op when the
/// receive pin didn't latch this one. rpi-hal's own GPIO handler (reached
/// through `rpi_hal_embassy::irq::dispatch`) leaves the event alone, since
/// no async wait is parked on this pin.
pub fn on_irq() {
    let peripherals = unsafe { pac::Peripherals::steal() };
    let lic = Lic::new(peripherals.LIC);
    if !lic.is_gpio_pending(RX_PIN) {
        return;
    }

    // The bank's line is shared across a range of pins, so confirm this pin
    // latched the event before acting, then ack it.
    let mut rx = unsafe { Pin::<RX_PIN, Input>::assume_mode(peripherals.GPIO) };
    if !rx.is_interrupt_pending() {
        return;
    }
    rx.clear_interrupt();

    // `infrared` wants `edge = is_low()` (active-low mark), matching its own
    // pin-based path.
    let now = Timer::new(peripherals.SYSTMR).now_micros();
    let edge = rx.is_low().unwrap_or(false);

    critical_section::with(|cs| {
        let mut decoder = DECODER.borrow_ref_mut(cs);
        let Some(state) = decoder.as_mut() else {
            return;
        };
        // `wrapping_sub` keeps the first edge (last_us == 0) harmless: a huge
        // gap just resets the decoder, which is the right idle behaviour.
        let dt = now.wrapping_sub(state.last_us) as u32;
        state.last_us = now;

        if let Ok(Some(cmd)) = state.receiver.event(dt, edge) {
            let queued = QUEUE.borrow_ref_mut(cs).push(Frame {
                addr: cmd.addr,
                cmd: cmd.cmd,
                repeat: cmd.repeat,
                at_us: now,
            });
            if !queued {
                OVERFLOWS.fetch_add(1, Ordering::Relaxed);
            }
        }
    });
}
