# CAD models

STEP models used by `../pi-ir-assembly.sc`.

| File | What | Source |
|---|---|---|
| `raspberry-pi-3b-plus.step` | Raspberry Pi 3 Model B+ (SolidWorks 2019 export, `Raspberrypimodel.STEP`) | Downloaded by the project author; original source and license not recorded |
| `fan-30x30x10.step` | Same Sky CFM-3010B-1130-373-20, 30×30×10 mm fan (stand-in; the case is sized for a 7 mm fan via `fan_t`) | https://www.sameskydevices.com/product/thermal-management/dc-fans/axial-fans/cfm-3010b-1130-373-20 |
| `ir-hat.step` | This repo's HAT, exported from `../../pcb` with KiCad 10 (`kicad-cli pcb export step`, 3D model paths pointed at `/usr/share/kicad/3dmodels/*.step`) | generated |

## Placement in the assembly

All models are placed in Pi coordinates: Pi board corner at the origin, microSD end at X=0, GPIO header along Y=56, Pi underside at Z=0. The HAT's underside is at Z=12.5 (11 mm above the Pi board, a standard 8.5 mm socket on the Pi's header).
