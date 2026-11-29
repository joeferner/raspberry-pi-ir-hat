#![no_std]
#![no_main]
// picoserve builds the router as one nested type per route, which goes past
// the default limit when the task pool computes its size.
#![recursion_limit = "256"]

//! Bare-metal firmware for the Raspberry Pi IR HAT on a Raspberry Pi 3
//! Model B+: it reports which remote button was pressed, and decides nothing
//! else.
//!
//! ```text
//! RCA remote --IR--> IR HAT + Pi 3B+ --MQTT--> broker --> Home Assistant
//!                   (decode, publish)                    (automations)
//! ```
//!
//! - **IR** ([`ir`]): NEC decode from GPIO17 edge interrupts, folded into
//!   presses by [`ir_remote`].
//! - **MQTT** ([`mqtt`]): Home Assistant discovery for one `event` entity,
//!   and an event per press. What a press does is Home Assistant's call.
//! - **HTTP** ([`web`]): the last ten presses, the board's state, settings,
//!   restart and OTA upload.
//!
//! # Order of bring-up
//!
//! Console, heap, card (settings and web pages), then the USB bus, which is
//! walked once to find the Ethernet chip (a LAN7800 on the 3B+; a LAN9514
//! on a 3B or 2B). Then the IR receiver, interrupts, the network stack, and
//! the executor.
//!
//! Nothing after the heap stops the boot except having no network at all:
//! a missing card runs on defaults, and a missing broker leaves the web
//! page working.

extern crate alloc;

// `macro_use`, so `logln!` -- the console `rpi_kickstart::console` holds --
// is in scope in every module without an import.
#[macro_use]
extern crate rpi_kickstart;

mod config;
mod ir;
mod mqtt;
mod storage;
mod web;

use core::cell::Cell;
use core::fmt::Write as _;

use embassy_executor::Spawner;
use embassy_net::{Stack, StackResources};
use embassy_time::{Duration, Timer as AsyncTimer};
use rpi_hal::mailbox::Mailbox;
use rpi_hal::usb::dwc2::Dwc2Host;
use rpi_hal::usb::ethernet::EthernetAsync;
use rpi_hal::usb::lan7800::Lan7800;
use rpi_hal::usb::lan9514::Lan9514;
use rpi_hal::{halt, irq, lic::Lic, pac, timer::Timer, uart::Uart, usb};
use rpi_hal_embassy::channel as ch;
use rpi_hal_embassy::ethernet::{EthernetConfig, EthernetRunner};
use rpi_hal_embassy::{Executor, time_driver};
use rpi_kickstart::console::ring;
use rpi_kickstart::net::{self, Interface};
use rpi_kickstart::site::Site;
use static_cell::StaticCell;

/// The firmware's version, reported on the console, the status API and to
/// Home Assistant.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Largest frame the queue pair carries.
const MTU: usize = rpi_hal_embassy::ethernet::MTU;
/// Frames queued in each direction between the Ethernet driver and the
/// stack.
const RX_QUEUE: usize = 4;
const TX_QUEUE: usize = 4;

/// Sockets: the web pool, MQTT's TCP socket, mDNS's and syslog's UDP
/// sockets, DNS (for the broker's name), DHCP, and one spare. Too few shows up as a web server
/// panic inside `embassy-net` or a "could not be sent", neither of which
/// looks like a socket count.
const SOCKETS: usize = web::POOL_SIZE + 6;

/// Longest hostname `embassy-net` puts in DHCP option 12.
const DHCP_HOSTNAME_MAX: usize = 32;

static UART: StaticCell<ring::Tee<Uart>> = StaticCell::new();
static TIMER: StaticCell<Timer> = StaticCell::new();
static DWC2: StaticCell<Dwc2Host> = StaticCell::new();
static STATE: StaticCell<ch::State<MTU, RX_QUEUE, TX_QUEUE>> = StaticCell::new();
static RESOURCES: StaticCell<StackResources<SOCKETS>> = StaticCell::new();
static EXECUTOR: StaticCell<Executor> = StaticCell::new();
static SITE: StaticCell<Site> = StaticCell::new();

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    // Not `logln!`: the console may be mid-write, and re-entering it would
    // turn one panic into an endless pair of them.
    let peripherals = unsafe { pac::Peripherals::steal() };
    let mut uart = Uart::init(&peripherals.GPIO, peripherals.UART0);
    let _ = writeln!(uart, "PANIC: {info}");
    halt();
}

/// The handler the vector table branches to on every IRQ.
///
/// rpi-hal-embassy's dispatch services the System Timer `embassy-time` runs
/// on and the USB controller the Ethernet transfers park on; the IR receive
/// pin is this board's own. Both are checked every time, since more than one
/// can be pending at once. The IR edge goes first, because its timestamp is
/// the decode's whole input.
///
/// No `__unhandled_exception`: rpi-hal's `fault-report` defines it.
#[unsafe(no_mangle)]
pub extern "C" fn __irq_handler() {
    ir::on_irq();
    rpi_hal_embassy::irq::dispatch();
}

#[unsafe(no_mangle)]
pub extern "C" fn kmain() -> ! {
    let peripherals = unsafe { pac::Peripherals::steal() };
    rpi_kickstart::console::init(
        UART.init(ring::Tee::new(Uart::init(
            &peripherals.GPIO,
            peripherals.UART0,
        ))),
        || embassy_time::Instant::now().as_micros(),
    );
    logln!("ir board {VERSION}: starting");

    let timer: &'static Timer = TIMER.init(Timer::new(peripherals.SYSTMR));
    let mut mailbox = Mailbox::new(peripherals.VCMAILBOX);

    // Before anything allocates: the card's allocation table and the
    // settings both live on the heap.
    match rpi_kickstart::heap::init(&mut mailbox) {
        Ok(bytes) => logln!("heap: {} MiB", bytes / (1024 * 1024)),
        Err(e) => {
            logln!("heap: {e:?}");
            halt();
        }
    }

    // The card: settings and the web pages, then kept mounted for the
    // settings page and OTA.
    let (settings, site) =
        match storage::load(&peripherals.GPIO, peripherals.EMMC, &mut mailbox, timer) {
            Ok((text, mut volume)) => {
                let settings = load_settings(text);
                let site = load_site(&mut volume);
                if storage::CARD.install(volume).is_err() {
                    logln!("storage: card already installed");
                }
                (settings, site)
            }
            Err(e) => {
                logln!("storage: no card ({e:?}); running on defaults with no pages");
                let settings = config::Config::default();
                config::install(settings);
                (settings, Site::default())
            }
        };
    let site: &'static Site = SITE.init(site);
    set_running(settings);

    // USB: power, the MAC the Ethernet chip is programmed with, the host.
    if !usb::power_on(&mut mailbox) {
        logln!("usb: power-on failed");
        halt();
    }
    let mac = match mailbox.mac_address() {
        Ok(mac) => mac,
        Err(e) => {
            logln!("usb: MAC read failed: {e:?}");
            halt();
        }
    };
    let dwc2: &'static Dwc2Host = DWC2.init(Dwc2Host::init(
        peripherals.USB_OTG_GLOBAL,
        peripherals.USB_OTG_HOST,
        peripherals.USB_OTG_PWRCLK,
        timer,
    ));

    let mut hardware = net::Hardware::new().usb(dwc2);
    let interface = net::discover(&mut hardware, timer, mac, &net::Config::default());

    let Some(interface) = interface else {
        // Without a network this board does nothing useful. Rebooting gives
        // a cable plugged in later (or a switch that was slow to come up)
        // another chance, where halting would need someone to pull power.
        logln!("net: no interface; rebooting in 30 s");
        timer.delay_ms(30_000);
        rpi_hal::power::reboot();
    };
    logln!("net: using {}", interface.name());

    start(timer, dwc2, mac, settings, site, interface)
}

/// Parses the settings file, falling back to defaults (and saying why) if
/// it is missing or wrong.
fn load_settings(text: &'static [u8]) -> config::Config<'static> {
    let settings = if text.is_empty() {
        config::Config::default()
    } else {
        match config::parse(text) {
            Ok(settings) => settings,
            Err(problem) => {
                logln!(
                    "config: {}; running on defaults",
                    config::reason(&problem, text)
                );
                config::Config::default()
            }
        }
    };
    logln!("config: hostname {}", settings.hostname);
    match settings.mqtt {
        Some(mqtt) => logln!("config: mqtt {}:{}", mqtt.host, mqtt.port),
        None => logln!("config: no [mqtt] table; Home Assistant will not see this board"),
    }
    match settings.syslog {
        Some(syslog) => logln!("config: syslog {}:{}", syslog.host, syslog.port),
        None => logln!("config: no [syslog] table; the log stays on this board"),
    }
    logln!(
        "config: held volume publishes every {} repeats",
        settings.ir.hold_repeat_every
    );
    config::install(settings);
    settings
}

/// Reads `/WWW` into memory.
fn load_site(volume: &mut storage::Volume<'static>) -> Site {
    match rpi_kickstart::site::load(volume) {
        Ok(site) => {
            logln!("site: {} files", site.len());
            site
        }
        Err(e) => {
            logln!(
                "site: reading /{} failed ({e}); serving no pages",
                rpi_kickstart::site::WWW_DIR
            );
            Site::default()
        }
    }
}

/// The IR receiver, interrupts on, the queue pair, the Ethernet adapter, the
/// stack, and the executor. Never returns.
fn start(
    timer: &'static Timer,
    dwc2: &'static Dwc2Host,
    mac: [u8; 6],
    settings: config::Config<'static>,
    site: &'static Site,
    interface: Interface,
) -> ! {
    // Armed before interrupts go on, so the first edge finds the decoder
    // installed.
    ir::init();

    // From here on the interrupts are live, so nothing may still be blocking
    // on the USB controller.
    let peripherals = unsafe { pac::Peripherals::steal() };
    let lic = Lic::new(peripherals.LIC);
    time_driver::init(Timer::new(peripherals.SYSTMR), &lic);
    irq::enable_irq();

    let state = STATE.init(ch::State::new());
    let (ch_runner, driver) = ch::new(
        state,
        ch::driver::HardwareAddress::Ethernet(interface.mac()),
    );

    let spawn = move |spawner: Spawner, stack: Stack<'static>| {
        spawner.spawn(ir::drain_task(settings.ir.hold_repeat_every).unwrap());
        spawner.spawn(net_report_task(stack).unwrap());
        spawner.spawn(mdns_task(stack).unwrap());
        for id in 0..web::POOL_SIZE {
            spawner.spawn(web::web_task(id, stack, site).unwrap());
        }
        spawner.spawn(web::reboot_task().unwrap());
        if let Some(mqtt) = settings.mqtt {
            spawner.spawn(mqtt::mqtt_task(stack, mqtt, settings.hostname, mac).unwrap());
        }
        match settings.syslog {
            Some(syslog) => spawner.spawn(syslog_task(stack, syslog, settings.hostname).unwrap()),
            None => rpi_kickstart::syslog::disable(),
        }
    };

    match interface {
        Interface::Lan7800(dev, _) => {
            let runner = attach_ethernet(ch_runner, dev, dwc2, timer, mac, &lic);
            run(
                driver,
                settings.hostname,
                mac,
                |s| s.spawn(lan7800_task(runner).unwrap()),
                spawn,
            )
        }
        Interface::Lan9514(dev, _) => {
            let runner = attach_ethernet(ch_runner, dev, dwc2, timer, mac, &lic);
            run(
                driver,
                settings.hostname,
                mac,
                |s| s.spawn(lan9514_task(runner).unwrap()),
                spawn,
            )
        }
    }
}

/// Puts the Ethernet chip behind the queue pair and enables the USB
/// interrupt its transfers park on.
fn attach_ethernet<E: EthernetAsync + 'static>(
    ch_runner: ch::Runner<'static, MTU>,
    ethernet: E,
    dwc2: &'static Dwc2Host,
    timer: &'static Timer,
    mac: [u8; 6],
    lic: &Lic,
) -> EthernetRunner<'static, 'static, E> {
    let (Some(rx_channel), Some(tx_channel)) = (dwc2.alloc_channel(), dwc2.alloc_channel()) else {
        logln!("net: no free USB host channels for the stack");
        halt();
    };
    lic.enable_usb_irq();
    rpi_hal_embassy::ethernet::attach(
        ch_runner,
        ethernet,
        rx_channel,
        tx_channel,
        timer,
        // `all_multicast` so mDNS queries reach the responder.
        EthernetConfig {
            mac,
            all_multicast: true,
        },
    )
}

/// Builds the stack and runs the executor.
fn run(
    driver: ch::Device<'static, MTU>,
    hostname: &str,
    mac: [u8; 6],
    spawn_interface: impl FnOnce(Spawner),
    spawn: impl FnOnce(Spawner, Stack<'static>),
) -> ! {
    let resources = RESOURCES.init(StackResources::new());
    let mut dhcp = embassy_net::DhcpConfig::default();
    dhcp.hostname = dhcp_hostname(hostname);
    let (stack, runner) = embassy_net::new(
        driver,
        embassy_net::Config::dhcpv4(dhcp),
        resources,
        seed(mac),
    );

    EXECUTOR.init(Executor::new()).run(|spawner| {
        spawner.spawn(net_task(runner).unwrap());
        spawn_interface(spawner);
        spawn(spawner, stack);
    });
}

/// The stack's random seed, from the hardware RNG (via kickstart's entropy
/// pool) mixed with the MAC.
fn seed(mac: [u8; 6]) -> u64 {
    let mut seed = [0u8; 8];
    rpi_kickstart::entropy::fill(&mut seed);
    let mut seed = u64::from_le_bytes(seed);
    for byte in mac {
        seed = seed.rotate_left(8) ^ u64::from(byte);
    }
    seed
}

/// `name`, cut to what DHCP option 12 can carry here.
fn dhcp_hostname(name: &str) -> Option<heapless::String<DHCP_HOSTNAME_MAX>> {
    let truncated = name
        .get(..DHCP_HOSTNAME_MAX)
        .unwrap_or(name)
        .trim_end_matches('-');
    if truncated.is_empty() {
        return None;
    }
    heapless::String::try_from(truncated).ok()
}

/// The settings the board booted with. A save changes `config::current`,
/// not these: it takes a restart. Set once at boot.
static RUNNING: critical_section::Mutex<Cell<Option<config::Config<'static>>>> =
    critical_section::Mutex::new(Cell::new(None));

fn set_running(settings: config::Config<'static>) {
    critical_section::with(|cs| RUNNING.borrow(cs).set(Some(settings)));
}

/// The settings the board is running on.
pub fn running() -> config::Config<'static> {
    critical_section::with(|cs| RUNNING.borrow(cs).get()).unwrap_or_default()
}

/// The name the board answers to over mDNS: `mdns::run` asks through a
/// `fn() -> &'static str`.
fn hostname() -> &'static str {
    running().hostname
}

#[embassy_executor::task]
async fn mdns_task(stack: Stack<'static>) -> ! {
    rpi_kickstart::mdns::run(stack, hostname).await
}

/// Sends the console to the `[syslog]` collector. It has queued every line
/// since boot, so the bring-up goes out once DHCP has an address.
#[embassy_executor::task]
async fn syslog_task(
    stack: Stack<'static>,
    config: rpi_kickstart::syslog::SyslogConfig<'static>,
    hostname: &'static str,
) -> ! {
    rpi_kickstart::syslog::run(stack, &config, hostname, env!("CARGO_PKG_NAME")).await
}

#[embassy_executor::task]
async fn net_task(mut runner: embassy_net::Runner<'static, ch::Device<'static, MTU>>) -> ! {
    runner.run().await
}

#[embassy_executor::task]
async fn lan7800_task(runner: EthernetRunner<'static, 'static, Lan7800>) -> ! {
    runner.run().await
}

#[embassy_executor::task]
async fn lan9514_task(runner: EthernetRunner<'static, 'static, Lan9514>) -> ! {
    runner.run().await
}

/// Reports the lease, and any Ethernet bring-up failure the adapter
/// recorded rather than logged.
#[embassy_executor::task]
async fn net_report_task(stack: Stack<'static>) {
    logln!("net: waiting for DHCP");
    stack.wait_config_up().await;
    if let Some(config) = stack.config_v4() {
        logln!(
            "net: address {} -- try http://{}/",
            config.address,
            config.address.address()
        );
    }
    if let Some(error) = rpi_hal_embassy::ethernet::start_error() {
        logln!("net: something in Ethernet bring-up failed: {error:?}");
    }
    // Keep the lease line findable on a long-running console.
    loop {
        AsyncTimer::after(Duration::from_secs(3600)).await;
        if let Some(config) = stack.config_v4() {
            logln!("net: still at {}", config.address);
        }
    }
}
