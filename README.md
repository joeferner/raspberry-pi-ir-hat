# raspberry-pi-ir-hat

An IR receive/transmit HAT for the Raspberry Pi (`pcb/`), and bare-metal
firmware for a Raspberry Pi 3 Model B+ that decodes a remote and reports
which button was pressed to Home Assistant over MQTT. It's built on
[rpi-hal](https://github.com/joeferner/rpi-hal), with no Linux underneath.

```
RCA remote --IR--> IR HAT + Pi 3B+ --MQTT--> broker --> Home Assistant
                  (decode, publish)                    (automations)
```

The board reports button presses and decides nothing else. What a press does,
such as turning on the receiver and projector, is up to Home Assistant. The
layout and conventions follow
[epson-rs232-projector-network-bridge](https://github.com/joeferner/epson-rs232-projector-network-bridge),
so the two boards behave the same way.

## Hardware

| Part | |
|---|---|
| Board | Raspberry Pi 3 Model B+ (BCM2837B0), 64-bit `kernel8.img`, 5 V / 2.5 A supply |
| Network | On-board Ethernet (LAN7800 on the 3B+, LAN9514 on a 3B), DHCP. Wi-Fi is not used |
| Console | UART0 on GPIO14/15 (header pins 8/10), 115200 8N1 |

The HAT's pins:

| Signal | GPIO | |
|---|---|---|
| `IR_IN` | 17 | demodulated receiver output, idle high; edge interrupts |
| `IR_OUT` | 18 | transmit LED drive (unused) |
| `IR_IN_POL` | 25 | XOR polarity, driven low at boot (pass-through) |
| `IR_OUT_POL` | 23 | XOR polarity, driven low at boot (pass-through) |

## Building

```sh
cargo install cargo-binutils rpi-loader
make            # target/kernel8.img
make test       # the ir-remote crate's tests, on the host
make pre-commit # build, fmt, clippy, test, kernel
```

> **rpi-hal comes from a local checkout** of its `kickstart-mqtt` branch at
> `../raspberry-pi-bare-metal/rpi-hal`, which adds rpi-kickstart's shared
> `mqtt` session (also used by the Epson bridge). Once that branch is merged,
> switch `[patch.crates-io]` in `Cargo.toml` back to the git `main` branch.

## First card

```sh
cp ir.toml.example ir.toml   # set the MQTT broker
make sdcard                  # target/ir-sdcard.tgz
```

Unpack the archive onto the FAT32 boot partition of a blank card, plug in
Ethernet, and power up. The console shows the lease:

```
ir board 0.2.0: starting
net: using LAN7800
ir: decoding NEC on GPIO17; GPIO25 and GPIO23 low
net: address 192.168.68.47/22 -- try http://192.168.68.47/
mqtt: connected to 192.168.68.10:31884 as ir-b827eb...
ir: PowerToggle
```

The board keeps the old Linux bridge's `basement-ir` hostname and its
`192.168.68.47` reservation. Move the DHCP reservation to the Pi 3B+'s MAC.

## Updating over the network

```sh
make bundle HOST=basement-ir.local          # kernel, firmware, config.txt, web pages
make bundle-kernel HOST=basement-ir.local   # kernel only
```

Both keep `ir.toml` as the board has it. The settings page at
`http://basement-ir.local/` edits the same file. Changes take effect after a
restart. If the file has a wrong value, the console reports it with its line
and column, and the board runs on defaults: the web page works and MQTT
doesn't.

## Home Assistant

With an `[mqtt]` table in `ir.toml`, the board publishes an MQTT discovery
config, and Home Assistant creates a device with one event entity,
`event.basement_ir_remote`. The device is named by `[mqtt] device_name`
("Basement IR receiver" in the example, "IR receiver" if unset); the entity ID
comes from the hostname, so renaming the device doesn't change it. The MQTT
session (will, `online`, re-announcing, keep-alive, reconnecting) is
rpi-kickstart's `mqtt` feature. Nothing needs configuring on the
Home Assistant side. The broker must speak MQTT 5. For rumqttd in the home
cluster, that's port 31884.

| Topic | Retained | Payload |
|---|---|---|
| `ir/<hostname>/status` | yes, also the will | `online` / `offline` |
| `ir/<hostname>/event` | no | see below |
| `homeassistant/event/ir-<mac>/remote/config` | yes | discovery, re-sent when Home Assistant publishes `online` on `homeassistant/status` |

```json
{"event_type": "power_toggle", "repeat": 0}
{"event_type": "volume_up", "repeat": 3}
{"event_type": "unknown", "repeat": 0, "address": 1, "command": 13}
```

`event_type` is one of `power_toggle`, `volume_up`, `volume_down`, `mute` or
`unknown`. These rules are decided on the board, because they depend on NEC
repeat timing:

- The first frame of a press is always published, with `repeat: 0`.
- Holding volume up or down publishes every Nth NEC repeat
  (`[ir] hold_repeat_every`, default 3, about every 325 ms). That matches the
  ramp speed Node-RED had.
- Power, mute and unknown buttons are never published as repeats, so holding
  power counts as one press.
- Frames of the same button less than 200 ms apart are one press.
- An unknown button is published with its NEC address and command, so it can
  be mapped from Home Assistant's logbook.

Presses are never queued. While the broker is down they are dropped and
counted (see the page, or `events_dropped` in `/api/v1/status`), so a press
from a minute ago can't fire when the connection comes back.

## HTTP API

| Route | |
|---|---|
| `GET /api/v1/ir` | the last ten presses, newest first: `{"commands":[{"ageMs":1200,"addr":"0xa0","cmd":"0x40","repeats":7,"command":"VolumeUp","eventType":"volume_up"}]}` (`command` is `null` for an unknown button) |
| `GET /api/v1/status` | version, uptime, MQTT state, presses published and dropped |
| `GET`/`POST /api/v1/config` | settings |
| `POST /api/v1/restart` | |
| `GET /api/v1/log` | the console since boot |
| `POST /api/v1/ota` | bundle, used by `make bundle` (`IRHT` bundles only) |

## Layout

| Path | |
|---|---|
| `src/main.rs` | bring-up: console, heap, card, USB walk, IR, network, tasks; the IRQ handler |
| `src/ir.rs` | GPIO17 edge interrupt, NEC decode, press history |
| `src/mqtt.rs` | the event entity and presses (the session is `rpi_kickstart::mqtt`) |
| `src/web.rs` | HTTP routes |
| `src/config.rs`, `src/storage.rs` | `ir.toml` on the SD card |
| `ir-remote/` | the RCA table, press folding and what gets published (host-tested) |
| `www/` | the web page |
| `pcb/` | the HAT (KiCad) |
