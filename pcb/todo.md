# PCB TODO

## Fix these first

- [ ] **J1 hot-plug shorts the Pi's 3.3V rail.** J1 tip gets 3.3V directly through J5. While a plug is inserted, its grounded sleeve wipes past the tip contact and briefly shorts 3.3V to GND (can brown out / reboot the Pi). J2 doesn't have this problem because R4 limits current.
  - Add ~100Ω in series with the receiver supply plus 4.7–10µF on the jack side (the RC filter IR receiver datasheets recommend anyway), or a PTC fuse.
- [ ] **No ESD/overvoltage protection on any jack.** J1's signal goes straight into a U2 input; J3/J4 reach U1 through only 33Ω. A CT clamp with no burden can put out large voltages.
  - ESD diode array at the jacks (e.g. a 4-line part such as TPD4E05U06).
  - ~1kΩ series resistor on IR_IN.
  - ADC inputs: clamp diodes to the rails and 1–10nF to GND (also gives anti-alias filtering).
- [ ] **No mounting holes; not HAT size.** Four 3.5mm jacks are plugged and unplugged, and only the 40-pin header holds the board. At 50.75×59mm, the inner holes miss by ~2mm and the far hole by ~3mm.
  - Grow the board to the official 65×56.5mm HAT outline.
  - Add four M2.5 holes on the standard 58×49mm pattern.
- [ ] **IR transmitter is very weak.** (3.3V − ~1.3V) / 180Ω ≈ 11mA through the emitter; IR blasters normally run 50–100mA+ pulsed. Only a stick-on emitter right on the device's window works. 5V (P1.2) is unused.
  - Feed the emitter from 5V through ~33–47Ω (≈70–100mA at the 38kHz carrier's low duty cycle) and widen that trace.
  - Make it fail-safe: a polarity pin left high must not hold the LED on continuously (dropping the XOR from the TX path does this).
  - Add a 100k pulldown from Q1's gate to GND.

## Circuit improvements

- [ ] **ADC has no burden resistor.** Only correct for a voltage-output CT with a built-in burden (e.g. SCT-013-030).
  - Add a do-not-populate footprint across tip–sleeve for current-output CTs.
  - Replace the 100µF electrolytics (C6/C7) with 10µF ceramics; frees board space.
- [ ] **ADC reference is the Pi's noisy 3.3V rail.** The 1.65V bias comes from the same rail, so errors mostly cancel.
  - Add an RC filter on U1 pins 13/14 (Vref/Vdd), or use a small voltage reference.
  - Add bulk capacitance on 3.3V.
- [ ] **Polarity XOR is probably unnecessary.** Firmware just drives both polarity pins low; the Pi can invert in software (GPIO edges for RX, PWM polarity bit for TX).
  - Replace U2 with a buffer (e.g. 74LVC2G17) to keep GPIO protection; frees GPIO23 and GPIO25.
- [ ] **IR_IN LED (D1) is backwards.** With polarity low, the gate output idles high, so D1 is on at idle and blinks off on signal.
  - Drive D1 from a spare U2 gate wired as an inverter (pins 8–10 or 11–13 are unused), or from the inverted signal.
- [ ] **J5/J6 jumper blocks only support one wiring.** Standard jumpers only connect straight across (tip = power, ring = signal, sleeve = GND); other pinouts need jumper wires.
  - Either hard-wire one pinout, or use solder jumpers / a 3×3 matrix if several are really needed.
- [ ] **No HAT ID EEPROM** (ID_SD/ID_SC, pins 27/28, unconnected). Doesn't matter for bare-metal firmware, but required to be a spec "HAT". Optional.
