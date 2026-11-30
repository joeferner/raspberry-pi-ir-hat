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
- [ ] label ports and jumpers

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

## Mechanical (for the 3D-printed case)

Found while modelling the board, Pi 3B+ and a lid-mounted 30mm fan in SolidCraft ([cad/pi-ir-assembly.sc](../cad/pi-ir-assembly.sc)). Coordinates below are in Pi coordinates: Pi corner at the origin, SD-card end at X=0, GPIO header along Y=56, Pi underside at Z=0. The HAT's underside is at Z=12.5.

- [ ] **Add a fan header.** The fan sits in the lid, so the cable has to reach the board with the lid lifted off.
  - 2-pin 5V/GND connector (JST-PH or 2.54mm), near the edge under the fan so the cable stays short.
  - Optional: a low-side MOSFET from a free GPIO (GPIO22/24/27) so firmware can switch or PWM the fan; same parts as the Q1 stage.
- [ ] **Jacks sit too far back from the case wall.** The jack fronts are flush with the board edge at X=0, but the Pi's microSD card sticks out to X=-2.4. Allowing clearance plus a 2mm wall puts the outer wall face around X=-5, so a molded plug's overmold hits the wall before the plug seats.
  - Extend the board edge at the jack end and/or let the jack noses overhang it so the jack fronts land at the outer wall face (~5mm past the Pi edge).
  - Alternative: panel-mount jacks with a nut on the wall, wired to the board.
- [ ] **Status LEDs can't be seen inside the case.** D1/D2 are in the middle of the board (around X 43–47, Y 43–45).
  - Move them to the jack edge, next to their jacks, as right-angle (side-view) LEDs so they shine through holes in the wall; or leave room for light pipes.
- [ ] **Jumper headers set the case height.** J5/J6 (2×3 male headers) are the tallest parts on the board, 8.6mm above the HAT (top at Z≈22.6). The lid fan has to clear them, so they add ~8mm to the case height.
  - Replace them with solder jumpers, or hard-wire the pinout (see the J5/J6 item above). The tallest parts would then be C6/C7 (5.3mm), or SOICs (~1.75mm) once those are swapped for ceramics (see the burden-resistor item).
- [ ] **Keep a clear zone under the fan.** Choose a 30×30mm area for the lid fan (24mm hole spacing, 29.4mm opening) and keep tall parts out of it.
- [ ] **The HAT blocks airflow to the Pi's SoC.** The HAT covers the SoC, so a lid fan only cools the HAT.
  - Add a cutout or slots in the HAT over the SoC (position from the official Pi 3B+ mechanical drawing), under the fan zone.
- [ ] **Mounting holes for the case.** On top of the HAT-outline item above: four M2.5 holes on the Pi's 58×49mm pattern (holes at X 3.5/61.5, Y 3.5/52.5), with a ~6mm copper/part keepout, so case screws clamp the Pi and HAT on standoffs.
- [ ] **Make KiCad's STEP export match the real board.**
  - P1 uses a male pin-header model on top; the real board has a female 2×20 socket underneath. Use a PinSocket_2x20 model on the bottom side.
  - The custom jack footprint (`54-00174_TEN`) has no 3D model. Add one, or at least a box with the real height (the case model uses a guessed 6mm, `jack_h`).
  - 3D model paths use `${KICAD8_3DMODEL_DIR}`, which KiCad 10 doesn't define, so the export comes out with no parts. Update them to the current library variable.
