# AGENTS.md

> Guidance for AI coding agents working in this repo. Read this first.
> **Before building, changing, or debugging anything: verify live state** (read the actual
> code, schema, config, and deployed branch). Do not act on stale assumptions.

<!-- agents-md:begin id=communication -->
## Talking to the human

How to format replies. The reader works in a terminal and finds dense walls of text hard to parse.

- Lead with the answer in one sentence. Put the detail after it.
- Short paragraphs, 2 to 3 sentences max, with a blank line between them.
- Bold at most one thing per message. If everything is bold, nothing stands out.
- Three or more items become a list, not a packed paragraph.
- No em-dashes. Use a period or a comma.
- No emojis in replies unless the human asks for them.
- Plain language over jargon. Explain as if the reader is smart but not deep in this stack.
- Keep replies short. If a reply would run long, give the headline and ask before expanding.
- End with at most one question.
<!-- agents-md:end id=communication -->

<!-- agents-md:begin id=overview -->
## Overview
Huerig is a Windows display utility in Rust, crate `huerig`. It assigns ICC profiles, loads `vcgt` into the GDI ramp, and watches that ramp. No measurement, no Argyll, no `dispwin`. Work proceeds in stages; do not start the next stage until the maintainer asks. Stage 8, DDC sliders, does not start on its own. Stage 9, the calibration graph and the comparison of the calibration-time record with sRGB, Adobe RGB, and Display P3, comes after DDC and also does not start on its own.
<!-- agents-md:end id=overview -->

<!-- agents-md:begin id=commands -->
## Commands
There is no separate install script. Cargo fetches crates on build. Put `%USERPROFILE%\.cargo\bin` on `PATH`. Build the user exe with `CARGO_TARGET_DIR=d:\Dev\huerig\target`.

- Build: `$env:CARGO_TARGET_DIR='d:\Dev\huerig\target'; cargo build`
- Test: `$env:CARGO_TARGET_DIR='d:\Dev\huerig\target'; cargo test -- --test-threads=1`
- Format: `cargo fmt`
- Refresh snapshots: `$env:UPDATE_SNAPSHOTS='1'; cargo test -- --test-threads=1`
- Debug exe: `d:\Dev\huerig\target\debug\huerig.exe`
<!-- agents-md:end id=commands -->

<!-- agents-md:begin id=testing -->
## Testing
Unit tests live in `src/` modules. Picture tests use `egui_kittest` and compare `tests/snapshots`. Run `cargo test -- --test-threads=1`. A change is done when format, those tests, and the debug build succeed. Do not open the Huerig window in a build session.
<!-- agents-md:end id=testing -->

<!-- agents-md:begin id=structure -->
## Project structure
- `src/main.rs`: headless start, tray loop, window on **Open Huerig**, Settings from the tray menu
- `src/ui.rs`: window and settings drawing, picture tests
- `src/locale.rs`: English default, optional Czech, `%APPDATA%\Huerig\settings.json`
- `src/displays.rs`: monitors, gamma ramp, visual-test ramps
- `src/watch.rs`: ramp watch and process exceptions. The interval is `watch_seconds` in settings, default 5. A toast is sent once when a rewrite still does not match, and once when the ramp is restored three times in one minute
- `src/wcs.rs`: short `--wcs-default` / `--wcs-query` / `--wcs-assign` process
- `src/choice.rs`: saved profile versus the Windows assignment
- `src/icc.rs`: selective ICC read; `HUERIG_TEST_PROFILE` is an optional test-only ICC path
- `src/icons.rs`: tray and window pictures from `assets/`, recoloured in memory
- `src/hover.rs`: tray hover window with display facts and coloured calibration status
- `src/phonebox.rs`: PhoneBox client. Posts the watched-display list to `phonebox_url`. Failures are logged and ignored. Verbose second lines follow the green, yellow and red Settings checkboxes
- `src/notify.rs`: Windows toast worker. Registers AppUserModelID, a Start Menu shortcut, and `%APPDATA%\Huerig\icon.png`. The large toast picture follows the notice kind: green check, amber warning, or red cross. `notify::show` can be called from anywhere. Failures are logged and ignored
- `src/startup.rs`: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value `Huerig`
- `assets/`: `icon.png`, `icon_tray.png`
- `vendor/egui_phosphor_icons`: Phosphor icons built against egui 0.38
- DisplayCAL reference, read only for one named function: `d:\Dev\displaycal-py3`
<!-- agents-md:end id=structure -->

<!-- agents-md:begin id=conventions -->
## Code style & conventions
- Rust edition 2024. Format with `cargo fmt`.
- eframe 0.38, glow only. `App` uses `logic` and `ui`. `CentralPanel::show` takes `&mut Ui`.
- Window strings go through `locale`. English is the default; Czech is optional.
- Each display has its own working profile, keyed by device key. The Windows assignment is the default. A saved choice does not assign by itself.
- `settings.json` fields: `language`, `names`, `exceptions`, `profiles`, `run_at_startup`, `tray_mode`, `tray_icons`, `watch_seconds`, `ignored`, `phonebox_push`, `phonebox_url`, `phonebox_verbose_green`, `phonebox_verbose_yellow`, `phonebox_verbose_red`, `tray_notifications`, `tray_notify_failed`, `tray_notify_fight`.
- Do not read or migrate old `displays.txt`, `exceptions.txt`, or `settings.txt`.
- ICC files are not reserialized. The parser reads `desc`, table `vcgt`, and profile ID.
<!-- agents-md:end id=conventions -->

<!-- agents-md:begin id=git -->
## Git & PR workflow
Default branch `master`. The first commit message is a short English sentence. Commit only when asked. Do not push unless asked.
<!-- agents-md:end id=git -->

<!-- agents-md:begin id=gotchas -->
## Gotchas & hard-won lessons
- eframe 0.38 shows the window after the first frame, even with `with_visible(false)`. Start with no eframe window. Create it only on **Open Huerig**, already visible, height fitted to collapsed content. **Settings** from the tray opens only the Settings window.
- Set per-monitor DPI awareness before listing displays or creating the tray hover window. Without it, Windows scales the hover window and the first menu can show a virtualized resolution.
- Tray hover sits above the taskbar. When the icon is in the overflow flyout, sit above that flyout (`TopLevelWindowForOverflowXamlIsland` on Windows 11, `NotifyIconOverflowWindow` on older Windows). Otherwise the popup covers the icon.
- The tray right-click menu is modal. Hide the hover as soon as a mouse button goes down on the icon, before that menu opens. Otherwise the popup stays until the menu closes.
- Ask WCS only in the short child process. Those calls leak handles.
- An 8-bit ramp match gets one write of the full `vcgt` curve. Keep the 8-bit status only when the driver still returns the rounded curve, and do not rewrite it on every watch tick. A running visual test holds the test ramp; watch re-applies that ramp until the test ends.
- Snapshot tests need `-- --test-threads=1`. A sandbox `cargo test` can move `CARGO_TARGET_DIR` away from `d:\Dev\huerig\target`.
- `cargo test` snapshot updates need `UPDATE_SNAPSHOTS=1`. Leave that unset for a normal run.
<!-- agents-md:end id=gotchas -->

<!-- agents-md:begin id=security -->
## Security & secrets
No `.env` file. User settings live in `%APPDATA%\Huerig\settings.json` and are not committed. Do not copy that file into the repo.
<!-- agents-md:end id=security -->

<!-- agents-md:begin id=boundaries -->
## Boundaries
The most important section. Keep it current.

- ✅ **Always**: read the live code before changing it; build with `CARGO_TARGET_DIR=d:\Dev\huerig\target`; run `cargo test -- --test-threads=1`; put window text through `locale`.
- ⚠️ **Ask first**: adding a dependency; starting stage 8 DDC; starting stage 9 curves and colour-space comparison; changing the `settings.json` schema; stopping a running `huerig.exe`.
- 🚫 **Never**: Argyll or `dispwin`; measurement; reading old TXT config; adding `craft-libs`; opening the window during a build session; committing unless asked.
<!-- agents-md:end id=boundaries -->

## Notes
<!-- Human-owned. Anything you write here is never touched by re-runs of agents-md. -->
- Next stage starts only when the maintainer asks. Stage 8 is DDC sliders (`dxva2`). Stage 9 is the calibration graph and the comparison of the calibration-time record with sRGB, Adobe RGB, and Display P3.

---
<!-- Generated and maintained by agents-md (https://github.com/eugeniughelbur/agents-md).
     Content INSIDE `agents-md:begin/end` markers is refreshed on re-run, unless you edited it:
     an edited section is kept as you left it. Empty a section (keep its markers) to regenerate it.
     Everything OUTSIDE the markers (including ## Notes) is yours and is preserved. -->
