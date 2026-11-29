# Installing GOR

GOR is a local-first sandbox. **The network is needed only to download the package** (or, for a source build, the
build tools, crates and MuJoCo). After that, everything runs offline.

> Indicative simulation - fictional profiles and authored outages - not validated for operational planning.

## 1. Initial install requirements (one time, network needed)

### To run the packaged build

| Need | Detail |
| --- | --- |
| Windows 11, x64 | The only platform the package was built and tested on (see `KNOWN_LIMITS.md`). |
| The zip | `gor-<version>-windows-x64.zip` (about 19 MiB; size and SHA-256 are in `RELEASE_NOTES.md`). |
| Visual C++ Redistributable 2015-2022 (x64), **14.40 or newer** | **Install once if it is not already on the machine** (Microsoft's `vc_redist.x64.exe`). `gor.exe`, `gor-view3d.exe`, `gor-headless.exe` and `mujoco.dll` import `vcruntime140.dll` / `msvcp140.dll`. The build laptop only has an older (14.29) redist, and older DLLs placed next to `mujoco.dll` break it, so they are **not** shipped app-locally. `RELEASE_NOTES.md` says what the build actually did. |
| A GPU driver with OpenGL (optional) | Only the optional 3D view needs an OpenGL context (compatibility profile, 3.3+). Without it the 2D views work and the app says "3D unavailable". |
| About 150 MiB free disk | Plus room for your runs (every snapshot of a run is recorded; long runs use memory and disk). |

#### Visual C++ runtime: check and install

The package does **not** contain the Visual C++ runtime; `mujoco.dll` (and the Rust executables) import `VCRUNTIME140.dll`,
`VCRUNTIME140_1.dll`, `MSVCP140.dll` and `MSVCP140_ATOMIC_WAIT.dll`. The runtime must be **14.40 or newer (x64)**: an older
`vcruntime140.dll` next to or ahead of `mujoco.dll` stops it initialising (error `0xC0000142`), which is why GOR does not ship
the 14.29 runtime found on the build machine.

```powershell
# installed version (needs 14.40 or higher; the verification host has v14.50.35719.00)
(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64').Version
(Get-Item $env:SystemRoot\System32\vcruntime140_1.dll).VersionInfo.FileVersion
# install or upgrade (Microsoft's own installer, one time, needs the network and admin rights)
winget install --id Microsoft.VCRedist.2015+.x64 -e      # or download vc_redist.x64.exe from https://aka.ms/vs/17/release/vc_redist.x64.exe
```

If the runtime is missing or too old, `gor.exe` / `gor-view3d.exe` / `gor-headless.exe` stop at start with a system message
("VCRUNTIME140_1.dll was not found") or `0xC0000142`; installing the redistributable fixes it. `gor-headless` in the Linux
container needs none of this.

### To build from source (additionally)

| Need | Detail |
| --- | --- |
| Rust via `rustup` | `rust-toolchain.toml` pins **1.99.1**; `rustup` installs it on first `cargo` call. |
| Visual Studio Build Tools (MSVC) | The "Desktop development with C++" workload. |
| PowerShell 7 (`pwsh`) | The scripts require it. |
| Network, once | `cargo` fetches crates, and `pwsh scripts/setup.ps1` fetches MuJoCo 3.17.0 (SHA-256 pinned; a changed archive is rejected). |
| Python 3 (optional) | `scripts/package.ps1` uses `python -I scripts/pe_imports.py` for the DLL audit. |

```powershell
pwsh scripts/setup.ps1                 # MuJoCo, once
pwsh scripts/build.ps1 -Release        # gor.exe, gor-view3d.exe, gor-headless.exe
pwsh scripts/test.ps1 -Quick           # or without -Quick for the full set
pwsh scripts/package.ps1               # dist/gor-<version>-windows-x64.zip
```

## 2. Verify the download

The SHA-256 of the zip is in `RELEASE_NOTES.md` and in `dist/<name>.zip.sha256`.

```powershell
(Get-FileHash .\gor-<version>-windows-x64.zip -Algorithm SHA256).Hash.ToLower()
```

Compare it with the published value. After unzipping, every file is listed in `SHA256SUMS`:

```powershell
pwsh scripts/verify_package.ps1 .\gor-<version>-windows-x64.zip     # from a source checkout
```

A checksum detects damage and accidental change, **not forgery**: if the hash and the zip come from the same place,
an attacker who replaced one replaced both. Only re-running the evidence reproduces a result.

## 3. Install

Unzip anywhere you can write to (for example `C:\Tools\gor`). There is no installer, no registry entry and no service.
Keep the folder together: `gor.exe` finds `gor-view3d.exe`, `mujoco.dll` and `assets\` beside itself.

## 4. Launch

```powershell
.\gor.exe                  # start screen; 2D and, if available, 3D
.\gor.exe --no-3d          # 2D only; the 3D worker is never started
.\gor.exe --probe-3d       # prints "3D probe: OK ..." or "3D probe: FAULT: ...", then exits
.\gor-headless.exe smoke   # no window: verifies packs, runs the demonstration pair, checks parity
.\gor-headless.exe pack verify
.\gor-headless.exe --help
```

The sample exercise **Ridge Road** opens from the start screen ("Open Ridge Road"); the regional atlas from
"Open the regional atlas".

## 5. Offline use

* Everything works with the network disconnected: the atlas, the exercise, edits, runs, comparison, bundles.
* The programs contain no network client and no telemetry. `scripts/offline_check.ps1` shows this by a `cargo tree`
  audit and by running the packaged `smoke` with a dead proxy. **Physically disabling the network is a manual check**:
  turn Wi-Fi/Ethernet off, run `gor.exe`, open Ridge Road, run, export a bundle and import it again.
* Your data lives in the **profile directory**: `GOR_HOME` if set, otherwise `%APPDATA%\gor`
  (`--profile-dir <dir>` overrides it per run). It holds profiles, revisions, plans, runs and exports. Nothing else on
  the machine is written to, apart from folders you choose for exports and captures.
* To start with a clean profile, point `GOR_HOME` at an empty folder: `$env:GOR_HOME = "$env:TEMP\gor-fresh"`.

## 6. Uninstall

Delete the unzipped folder. To remove your data as well, delete the profile directory (`%APPDATA%\gor` or `GOR_HOME`).

## 7. Troubleshooting

| Symptom | What to do |
| --- | --- |
| "3D unavailable" | Expected on a machine without a usable OpenGL driver. The 2D views and everything else keep working. Run `gor.exe --probe-3d` for the reason, update the graphics driver, or use `--no-3d`. |
| "The code execution cannot proceed because ... .dll was not found" | A file was removed from the folder, or the Visual C++ Redistributable is missing. Re-extract the zip; if `vcruntime140.dll`, `vcruntime140_1.dll` or `msvcp140.dll` is named, install the Microsoft Visual C++ Redistributable (x64, 14.40+) once. |
| Windows SmartScreen "Windows protected your PC" | The programs are not code-signed. Choose "More info" then "Run anyway" only if the zip's SHA-256 matches the published one. |
| "The bundled assets were not found" | `assets\` must sit beside `gor.exe`. Pass `--assets <dir>` or set `GOR_ASSETS`. |
| Antivirus quarantines a file | Restore it and re-check against `SHA256SUMS`. |
| `scripts/setup.ps1` reports a SHA-256 mismatch | The MuJoCo download was not the pinned archive; nothing was installed. Do not override it. |
| Headless container | See `docker/README.md` (Linux, `--network none`). |
