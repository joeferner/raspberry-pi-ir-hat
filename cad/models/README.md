# CAD models

STEP models used by `../pi-ir-assembly.sc`.

| File | What | Source |
|---|---|---|
| `raspberry-pi-3b-plus.step` | Simplified Raspberry Pi 3 Model B+ ("Rough Pi Model") by Anson Biggs | https://gitlab.com/MisterBiggs/MyModels/tree/master/Rough%20Pi%20Model (MIT, notice below) |
| `fan-30x30x10.step` | Same Sky CFM-3010B-1130-373-20, 30×30×10 mm fan (stand-in; the case is sized for a 7 mm fan via `fan_t`) | https://www.sameskydevices.com/product/thermal-management/dc-fans/axial-fans/cfm-3010b-1130-373-20 |
| `ir-hat.step` | This repo's HAT, exported from `../../pcb` with KiCad 10 (`kicad-cli pcb export step`, 3D model paths pointed at `/usr/share/kicad/3dmodels/*.step`) | generated |

## Rough Pi Model license

MIT License

Copyright (c) 2018 Anson Biggs

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
