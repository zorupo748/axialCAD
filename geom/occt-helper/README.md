# OCCT geometric helper (componente geométrico aislado)

Helper process that provides axialCAD's 3D solid kernel operations through
Open CASCADE Technology (OCCT) 7.9.3. It is the **isolated geometric
component** (see `docs/adr/0002-occt-kernel.md`) and the default kernel of the
desktop app: a
separate process the Rust application talks to over JSON lines on
stdin/stdout, so a kernel crash can never take down the application and the
Rust side needs **no `unsafe`**.

## Build

```sh
# OCCT_ROOT must point to a prefix with include/opencascade and lib/libTK*.so
# (a system OCCT 7.9.3 install, or an extracted package). Default: /usr.
OCCT_ROOT=/path/to/occt ./build.sh            # produces ./occt-helper
OCCT_ROOT=/path/to/occt ./build.sh /tmp/helper # custom output path
```

Without a suitable system OCCT, `./build-occt.sh <prefix>` builds the toolkits
the helper needs from the official 7.9.3 sources (checksum verified); then use
`OCCT_ROOT=<prefix>`. It needs CMake and a C++ compiler.

The binary is **not committed**; build it on each machine. The app looks for it
in this order:

1. `AXIALCAD_OCCT_HELPER`, when set.
2. Next to its own executable: `../libexec/axialcad/occt/` (Linux packages),
   `../Resources/occt/` (macOS), `occt/`, or the same directory.
3. `geom/occt-helper/` of the checkout that `target/` belongs to.
4. `PATH`.

A single request (a command is many) that takes longer than 120 s, or 900 s in the
helper of a background calculation, kills the helper and fails; the next one starts it
again. `AXIALCAD_OCCT_TIMEOUT` sets both limits, in seconds.

## License (LGPL-2.1 with exception)

OCCT is licensed under **GNU LGPL 2.1 with the Open CASCADE exception**
(version 1.0). The full texts ship in this directory:

- `LICENSE-OCCT.txt` — GNU LGPL 2.1.
- `OCCT-LGPL-EXCEPTION.txt` — the Open CASCADE exception, which allows
  object code incorporating OCCT header material to be distributed under
  terms of our choice, provided prominent notice is given (given here, in
  `ATTRIBUTION.md`, in `README.md` and in the About window).

This component links OCCT **dynamically** and runs as a **separate
process**: the OCCT libraries remain replaceable and rebuildable by the
user, as the license requires. To satisfy the source-access obligation,
the corresponding sources for the distributed version are available from
the upstream project: **https://dev.opencascade.org/** (release 7.9.3;
Git mirror: https://github.com/Open-Cascade-SAS/OCCT, tag `V7_9_3`).

axialCAD's own code in this directory (`occt_helper.cpp`, `build.sh`, `build-occt.sh`) is
MIT/Apache-2.0 like the rest of axialCAD. It only uses OCCT's public API;
**OCCT itself is not modified**. If axialCAD ever patches OCCT internally,
those patches must be released under LGPL-2.1.

## Protocol

See `PROTOCOL.md`. Summary: one JSON object per line in, one out; every
request carries `op` and `id`; responses echo `id` and either result fields
or `error`. Kernel failures are returned as errors — the Rust side never
falls back to another backend silently (project rule).
