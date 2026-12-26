# Third-Party Notices

Beginning with **v3.4.5**, PreySense is licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** (see [`LICENSE`](LICENSE)). Prior public releases (v3.4.3 and earlier) remain licensed under the MIT License as originally published.

PreySense incorporates, derives from, or bundles the following third-party open-source components and dependencies. Research-only references that did not contribute source code are documented in [`docs/engineering-references.md`](docs/engineering-references.md) and [`README.md`](README.md).

---

## RaptorSense (Lighting Engine, Audio Spectrum, Key Hook, Layout, and Animations)

- **Source:** https://github.com/aaronparayil/RaptorSense (upstream baseline `5fa59de`, v1.9.1+)
- **Author:** aaronparayil and RaptorSense contributors
- **License:** GNU General Public License v3.0 or later (`GPL-3.0-or-later`)

PreySense's software lighting engine (`PreySense.Lighting/Upstream/`)—including the 120+ per-key and zone effects, frame composition, `LedCurve`, WASAPI loopback spectrum analyzer and beat detector, privacy-preserving cell-only `WindowsKeyHook`, physical layout geometry and scan-code mapping, and JSON animation/profile formats—is derived from RaptorSense by **aaronparayil** and RaptorSense contributors under `GPL-3.0-or-later`.

```text
Copyright (C) 2026 aaronparayil and RaptorSense contributors

This program is free software: you can redistribute it and/or modify
it under the terms of the GNU General Public License as published by
the Free Software Foundation, either version 3 of the License, or
(at your option) any later version.

This program is distributed in the hope that it will be useful,
but WITHOUT ANY WARRANTY; without even the implied warranty of
MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
GNU General Public License for more details.

You should have received a copy of the GNU General Public License
along with this program.  If not, see <https://www.gnu.org/licenses/>.
```

---

## TrueSense (`KeyMap.cs`)

- **Source:** https://github.com/Order52/truesense
- **License:** MIT License
- **Scope:** The Predator Helios 16 `PH16-71` Chicony (`04F2:0117`) per-key cell map in `KeyMap.cs` (inherited via RaptorSense).

```text
MIT License

Copyright (c) 2026 The TrueSense contributors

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
```

---

## Vadivam Icons

- **Source:** https://github.com/praveenjuge/vadivam
- **Distribution:** [icons-d2](https://icons.d2studio.dev/) (`@icons-d2/svg` 0.1.0)
- **License:** MIT

```text
MIT License

Copyright (c) Praveen Juge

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
```

---

## Lucide Icons

- **Source:** https://github.com/lucide-icons/lucide
- **License:** ISC License (with MIT License for icons derived from Feather)

```text
ISC License

Copyright (c) 2026 Lucide Icons and Contributors

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

---

The following Lucide icons are derived from the Feather project:

airplay, alert-circle, alert-octagon, alert-triangle, aperture, arrow-down-circle, arrow-down-left, arrow-down-right, arrow-down, arrow-left-circle, arrow-left, arrow-right-circle, arrow-right, arrow-up-circle, arrow-up-left, arrow-up-right, arrow-up, at-sign, calendar, cast, check, chevron-down, chevron-left, chevron-right, chevron-up, chevrons-down, chevrons-left, chevrons-right, chevrons-up, circle, clipboard, clock, code, columns, command, compass, corner-down-left, corner-down-right, corner-left-down, corner-left-up, corner-right-down, corner-right-up, corner-up-left, corner-up-right, crosshair, database, divide-circle, divide-square, dollar-sign, download, external-link, feather, frown, hash, headphones, help-circle, info, italic, key, layout, life-buoy, link-2, link, loader, lock, log-in, log-out, maximize, meh, minimize, minimize-2, minus-circle, minus-square, minus, monitor, moon, more-horizontal, more-vertical, move, music, navigation-2, navigation, octagon, pause-circle, percent, plus-circle, plus-square, plus, power, radio, rss, search, server, share, shopping-bag, sidebar, smartphone, smile, square, table-2, tablet, target, terminal, trash-2, trash, triangle, tv, type, upload, x-circle, x-octagon, x-square, x, zoom-in, zoom-out

The MIT License (MIT) (for the icons listed above)

Copyright (c) 2013-present Cole Bemis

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
```

---

## NuGet Runtime Dependencies

All runtime-distributed NuGet packages in PreySense are license-compatible with `GPL-3.0-or-later`:

### NvAPIWrapper.Net (`0.8.1.101`)

- **Used by:** `PreySense.GpuPower`, `PreySense.Core` (and transitively `PreySense.Overlay`, `PreySense.Frontend`)
- **Author:** Soroush Falahati
- **Source:** https://github.com/falahati/NvAPIWrapper
- **License:** GNU Lesser General Public License v3.0 (`LGPL-3.0`, https://github.com/falahati/NvAPIWrapper/blob/master/LICENSE)
- **Compatibility & Notice:** Compatible with `GPL-3.0-or-later` (under LGPL-3.0 §§ 2(b) and 3, an LGPL-3.0 library may be combined and conveyed within a `GPL-3.0-or-later` work). Per upstream `NvAPIWrapper` terms, any modifications to `NvAPIWrapper` itself must be made public, and redistributions include this notice identifying the LGPL-3.0 license and upstream repository above.

```text
Copyright (C) 2018 Soroush Falahati (falahati.net)
Licensed under the GNU Lesser General Public License v3.0 (LGPL-3.0).
```

### NAudio.Wasapi & NAudio.Core (`2.2.1`)

- **Used by:** `PreySense.Lighting` (WASAPI audio loopback capture for music-reactive lighting)
- **Author:** Mark Heath
- **Source:** https://github.com/naudio/NAudio
- **License:** MIT License (`https://licenses.nuget.org/MIT`) — `GPL-3.0-or-later` compatible

```text
MIT License — Copyright (c) 2023 Mark Heath
```

### Screen Mirror graphics libraries

PreySense.Lighting uses these MIT-licensed libraries for desktop duplication and color sampling.

- [Vortice.Windows](https://github.com/amerkoleci/Vortice.Windows) provides Vortice.Direct3D11, Vortice.D3DCompiler, Vortice.DXGI and Vortice.DirectX (3.9.0).
- [Vortice.Mathematics](https://github.com/amerkoleci/Vortice.Mathematics) (2.1.0) provides graphics data types.
- [SharpGenTools](https://github.com/SharpGenTools/SharpGenTools) provides SharpGen.Runtime and SharpGen.Runtime.COM (2.4.2-beta).

```text
MIT License

Vortice.Windows and Vortice.Mathematics
Copyright (c) Amer Koleci and Contributors

SharpGen.Runtime and SharpGen.Runtime.COM
Copyright (c) 2010-2017 Alexandre Mutel, 2017-2023 Jeremy Koritzinsky, 2023-2024 Amer Koleci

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
```

### CommunityToolkit.Mvvm (`8.4.2`)

- **Used by:** `PreySense.Frontend`
- **Author:** Microsoft / .NET Foundation and Contributors
- **Source:** https://github.com/CommunityToolkit/dotnet
- **License:** MIT License (`https://licenses.nuget.org/MIT`) — `GPL-3.0-or-later` compatible

```text
MIT License — Copyright (c) .NET Foundation and Contributors. All rights reserved.
```

### .NET Windows Extensions (`System.Management` `10.0.2`, `System.Security.Cryptography.ProtectedData` `10.0.0`, `System.ServiceProcess.ServiceController` `10.0.0`, and transitive `System.CodeDom` `10.0.2`, `System.Diagnostics.EventLog` `10.0.0`)

- **Used by:** `PreySense.Core` (and transitively `PreySense.Overlay`, `PreySense.Frontend`)
- **Author:** Microsoft Corporation
- **Source:** https://dot.net/
- **License:** MIT License (`https://licenses.nuget.org/MIT`) — `GPL-3.0-or-later` compatible

```text
MIT License — Copyright (c) Microsoft Corporation. All rights reserved.
```

---

## Bundled Binaries & Compliance Status

### `PreySense.Core/Resources/PreySenseDriver.sys`

- **Binary Details:** `Low-Level Driver` v3.0.0.0 (50,216 bytes, SHA-256 `16f83f056177c4ec24c7e99d01ca9d9d6713bd0497eeedb777a3ffefa99c97f0`), Authenticode-signed by **TechPowerUp LLC**, `LegalCopyright: Copyright 2004-2020 (c). All rights reserved.`
- **GPL-3.0-or-later Audit Note:** Source code for `PreySenseDriver.sys` is **not** present in this repository and no OSI-approved open-source license grant is on file. While embedded inside `PreySense.Core` and distributed in `PreySense.exe`, this represents an open `GPL-3.0-or-later` Corresponding Source (§§ 1, 6) compliance item tracked for remediation (e.g., migrating to an open-source `GPL-3.0-or-later`-compatible driver or externalizing driver installation). See [`docs/architecture/raptorsense-upstream-integration.md`](docs/architecture/raptorsense-upstream-integration.md#bundled-binaries--system-libraries-audit).

---

## Development & Test-Only Dependencies (Not Distributed in `PreySense.exe`)

The following packages are referenced solely by `PreySense.Tests` during local/CI test execution and are **not** bundled or distributed in release builds:

- `MSTest` / `MSTest.TestFramework` / `MSTest.TestAdapter` / `MSTest.Analyzers` (`4.0.2`, Microsoft Corporation) — MIT License
- `Microsoft.NET.Test.Sdk` (`18.0.1`), `Microsoft.TestPlatform.*` (`18.0.1`), `Microsoft.Testing.Platform*` (`2.0.2`), `Microsoft.CodeCoverage` (`18.0.1`), `Microsoft.ApplicationInsights` (`2.23.0`), `Microsoft.DiaSymReader` (`2.0.0`), `Microsoft.Extensions.DependencyModel` (`6.0.2`) — MIT License
- `Newtonsoft.Json` (`13.0.3`, James Newton-King) — MIT License
- `Microsoft.Testing.Extensions.CodeCoverage` (`18.1.0`, Microsoft Corporation) — Microsoft Software License Terms (Microsoft .NET Library; test-only, excluded from distribution)

---

## Protocol & Hardware Research Acknowledgments

The following upstream open-source projects informed hardware protocol documentation without copying source code into PreySense (see [`docs/engineering-references.md`](docs/engineering-references.md) for the complete hardware/ACPI/power research catalog):

- **kbrgb** (`shwetankg07`, MIT) with ENE KB5130 effect numbers by `abduvaliy-engineer`
- **predator-sense** (`cleyton1986`, GPL-3.0)
- **acer-predator-turbo-and-rgb-keyboard-linux-module** (`JafarAkhondali`, GPL-3.0)
- **Linuwu-Sense** (`0x7375646F`, GPL-3.0)

---

## Trademarks & Descriptive Key Legends

- **Acer Predator Key Emblem:** "Predator", "PredatorSense", "Nitro", and "NitroSense" are trademarks of Acer Incorporated, used purely descriptively to identify compatible laptops and physical keycap legends (`PREDATORSENSE` monochrome silhouette in `RgbKeyboardLayout`). PreySense is an independent open-source project and is not affiliated with or endorsed by Acer Incorporated.
