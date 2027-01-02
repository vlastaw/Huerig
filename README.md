# Huerig

Huerig is a small Windows tray utility for people who already have ICC display profiles. It keeps the chosen profile assigned in Windows, loads the calibration curve from that profile into the display, and checks that the curve stays in place.

It does not measure a monitor, and it does not replace a calibration tool. It is a portable `huerig.exe`. It does not need administrator rights. On start it writes a Start Menu shortcut and a per-user AppUserModelID so Windows can show notifications.

![Huerig main window](docs/images/main-window.png)

The pictures in this README are interface snapshots from the test suite, not measurements of a real desk.

## What it does

- Shows each attached display, its current mode, and whether the calibration curve matches the working profile.
- Lets you pick a working ICC profile for each display. The Windows assignment stays the default until you choose otherwise. Saving a choice does not assign the profile by itself.
- Writes the profile calibration curve to the display when you ask, and only when the curve differs.
- Watches the curve on a timer and puts it back if something else changed it.
- Can show a Windows toast when calibration cannot be loaded, or when something else keeps changing the curve. Settings can turn those notices off.
- Leaves HDR displays alone, because writing the curve there is not reliable.
- Can pause while a listed program is running, or temporarily remove the calibration until that program exits.
- Offers short visual checks: remove calibration, a weak red picture, or a dimmed picture. These are checks, not a new calibration.
- Can show one tray icon for all displays, or one icon per display. Hover shows the display facts. Right-click opens the common actions.
- Can start with Windows, use English or Czech, and keep a custom name for each display.
- Can post the watched-display list to a local PhoneBox Pushed value widget.

![Technical details](docs/images/technical-details.png)

![Identify overlays](docs/images/identify.png)

![Settings](docs/images/settings.png)

## Download

Windows builds are on the [Releases](https://github.com/vlastaw/Huerig/releases) page. Download `huerig.exe` and run it. The first start stays in the tray. Open the window from the tray menu.

Settings live in `%APPDATA%\Huerig\settings.json`. The same folder holds `icon.png` for those notifications. The Start Menu shortcut is `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Huerig.lnk`.

## Contributions

Bug fixes and small improvements are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md).

Localizations are welcome. The pull request author should know the language and review any AI translation so the text makes sense.

The maintainer is happy to discuss any major functional upgrades or architectural changes. Before you spend time creating any of those, please open an Issue and wait for a response. The maintainer reserves the right to decline pull requests that add large new features or change the architecture without prior approval. Please keep those changes in a fork, so nobody spends time on a pull request that is unlikely to be merged.

## Roadmap

These parts are not in the current release:

- DDC sliders for brightness and related display controls.
- A calibration graph, and a comparison of the calibration-time record with sRGB, Adobe RGB, and Display P3.
- Checking GitHub for a newer release, and updating the portable exe.

## License

MIT. See [LICENSE](LICENSE).
