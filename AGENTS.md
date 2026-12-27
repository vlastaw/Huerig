# Huerig

Windows utilita pro správu displeje. Rust, ne Python a ne port DisplayCAL 1:1. Bez měření, bez Argyllu a bez `dispwin`. Jméno aplikace je Huerig, crate `huerig`. Texty v okně jsou česky.

The maintainer starts each stage. Pracuje po etapách a každou si sám spouští. Další etapa se nezačíná, dokud o ni neřekne.

## Kde co leží

- Aplikace: `d:\Dev\huerig`
- Reference (jen číst, jen konkrétní funkci): `d:\Dev\displaycal-py3`
- Plán etap: `local plan file`
- Debug exe: `d:\Dev\huerig\target\debug\huerig.exe`
- Release později: `d:\Dev\huerig\target\release\huerig.exe`
- Profil je po displejích. Výchozí je soubor, který má ten displej přiřazený ve Windows. `DEFAULT_PROFILE` v `src/icc.rs` zůstává jen pro test čtečky: optional local test profile.

Sandbox při `cargo test` umí odvést `CARGO_TARGET_DIR` do dočasné cache. Exe pro uživatele stavět s `CARGO_TARGET_DIR=d:\Dev\huerig\target`.

## Etapy 1–7 jsou hotové

`cargo test` prošel. Běžící `huerig.exe` nešel přepsat, nový build je `target\debug\huerig-stage45.exe`. Spuštění nechá ikonu v oznamovací oblasti. Pravé tlačítko: **Údaje o profilu** a **Ukončit**. Zavření okna aplikaci nechá v liště. **Ukončit** v nabídce ikony proces skončí. Zavření okna se ruší přes `CancelClose`, proto Ukončit nesmí posílat totéž zavření. Každý displej má vlastní pracovní profil. Klíč je device key. Nejdřív platí ruční volba v `%APPDATA%\Huerig\displays.txt`, pokud ten soubor existuje, jinak profil přiřazený ve Windows. **Vybrat profil** soubor jen uloží a načte. Přiřazení udělá až **Přiřadit profil**. **Znovu načíst** jen čte. **Nahrát kalibraci** u jednoho displeje zapíše rampu toho profilu jednou, a jen když se liší i po 8bitovém zaokrouhlení. **Přiřadit profil** nainstaluje původní bajty (`InstallColorProfile`) a nastaví je jako výchozí pro ten jeden displej. Chyba instalace začíná „Instalace profilu selhala“, chyba přiřazení „Přiřazení profilu selhalo“. Parser se do toho neplete. Dotaz i zápis WCS běží v krátkém procesu `huerig.exe --wcs-default` / `--wcs-query` / `--wcs-assign`, ať úniky z `WcsGetUsePerUserProfiles` a `WcsGetDefaultColorProfile` odejdou s ním. Shoda přiřazení je profile ID a velikost, ne název. Po úspěšném přiřazení se rampa jednou dorovná, protože Windows ji při asociaci umí smazat.

Hlídání v `src/watch.rs` běží i se schovaným oknem, poprvé hned a pak každých 5 sekund. U každého displeje vrací `vcgt` jeho pracovního profilu, a jen při neshodě, včetně 8bitového zaokrouhlení. Chybějící profil na jednom monitoru hlídání druhého nezastaví. Přiřazení profilu se v periodě nemění. Dotaz WCS se opakuje jen když je okno otevřené, nejvýš jednou za minutu. Když ruční volba není a Windows mezitím přiřadily jiný soubor, pracovní profil se při tom dotazu vymění. Známé kalibrátory, `flux.exe`, `dccw.exe`, `dispcal.exe`/`dispwin.exe` a madVR (`madhcctrl.exe`, `madvr.exe` nebo okno `madHcNetQueueWindow`) zápis na dobu běhu zastaví. Další procesy jsou v `%APPDATA%\Huerig\exceptions.txt`, jeden název na řádek. `reset` na konci řádku po dobu běhu nastaví lineární rampu `i * 257` a po skončení procesu se vrátí `vcgt`. Okno má sekci Hlídání. U každého displeje ukazuje jeho profil, rampu a přiřazení. Společný blok jednoho profilu nahoře není. DDC tam není.

U každého displeje jsou tři přepínače pro pohled očima: **Bez kalibrace** (lineární rampa `i * 257`), **Přehozené kanály** (červená s modrou) a **Převrácená kalibrace** (`65535 - hodnota`). Druhý stisk vrátí `vcgt`. Dokud test běží, hlídání rampu toho displeje nevrací. Výjimka s `reset` test ukončí a nastaví lineární rampu. **Nahrát kalibraci**, úspěšné **Přiřadit profil** a **Ukončit** kalibraci vrátí. Zavření okna do lišty test nechá běžet. Přiřazení profilu test nemění.

Čtečka v `src/icc.rs` bere z hlavičky profile ID (offset 84) a z tagů jen `desc` (`textDescription`) a tabulkové `vcgt`. Ostatní tagy včetně `A2B0` přeskakuje. Soubor se znovu neserializuje. Ověřený profil: 654548 B, popis obsahuje `XYZLUT+MTX`, `vcgt` 3×256×16 bitů, první vzorek 0, poslední nad 60000.

Okno je eframe 0.38. `App` má `logic` a `ui`, ne `update`. `CentralPanel::show` bere `&mut Ui`. Závislosti: `eframe` 0.38 bez výchozích features, jen `default_fonts` a `glow` (wgpu by tahalo víc). `tray-icon` 0.28. Ikony jsou Phosphor přes `egui_phosphor_icons`; vydání 0.5.0 z crates.io chce egui 0.36, proto v `vendor/egui_phosphor_icons` leží tatáž verze napojená na egui 0.38. Při startu se fonty registrují `add_fonts`. Tlačítka mají regular ikonu, aktivní a chybový stav fill. Levé kliknutí nabídku neotevírá. Okno startuje skryté. `logic` běží i ve skrytém okně a žádá překreslení po 200 ms, aby se nabídka dotazovala. Zavření kořenového viewportu se ruší přes `CancelClose`, pokud tray existuje. `build_tray` vrací `Result<TrayIcon, String>`, protože chyby menu a ikony nejsou `tray_icon::Error`.

Displeje jsou v `src/displays.rs`. `EnumDisplayMonitors` plus aktivní potomek z `EnumDisplayDevices` (příznaky active a attached). Jméno je popis z EDID v `HKLM\SYSTEM\CurrentControlSet\Enum\DISPLAY`, jinak `DeviceString`. Okno k tomu ukáže GDI zařízení, device key a plochu. Advanced Color jde přes `QueryDisplayConfig`: nejdřív typ 15 (`activeColorMode`, SDR / ACM / HDR), jinak typ 9 a bit `advancedColorEnabled`. Konstanty jsou ty opravené, ne staré 3 a 16.

Rampa se čte `CreateDC` + `GetDeviceGammaRamp` a hned `DeleteDC`. `vcgt` o 256 bodech se převede na 3×256×16 bitů (8bitový vzorek je `sample * 257`). Kratší tabulka, vzorec nebo chybějící tag se nesrovnává. Shoda na 8bitové mřížce `n * 257` (zaokrouhlení `(hodnota + 128) / 257`) je pořád stejná křivka: ovladač vrací jen 8 bitů a největší rozdíl je 128. Na tomhle počítači to tak vyšlo u LG ULTRAFINE (`\\.\DISPLAY1`) i LG Ultra HD (`\\.\DISPLAY2`), Advanced Color vypnuto. Přesná neshoda se vypisuje po kanálech. Rampa se srovnává s `vcgt` profilu toho displeje. „Jiný profil“ se ukáže, až je pracovní soubor jiný než ten, který má displej přiřazený ve Windows. Samo se přiřazení nepřepisuje.

Debug exe má desítky MB, protože je to neoptimalizovaný egui/winit/glow, ne kvůli čtečce. Zmenšování neřešit, dokud nebude release.

Vzhled etapy 1 je výchozí tmavé egui. Craft (PhotoCraft a spol.) se nebere jako crate `craft-libs`. Později jen stejný jazyk: mřížka 4 px, kontroly 24 px, panely `#323232`, akcent `#378ef0`.

## Etapa, která se sama nezačíná

8. DDC posuvníky (`dxva2`).

## Rozhodnutí, která už neotevírat

Loader 3D LUT nepočítá. `A2B0` použije Windows, až je soubor přiřazený. DisplayCAL tenhle profil zahodí, protože `ICCProfile` parsuje celý soubor a jakákoli výjimka ve `_retrieve_profile_vcgt` profil smaže. Selektivní čtení to obchází.

Ověření bez kolorimetru: WCS má jako výchozí tento soubor (velikost a profile ID, ne jen název) a GDI rampa sedí na `vcgt`. Při HDR nebo Advanced Color rampa obraz neřídí. Jestli aplikace sáhne po `A2B0` nebo po matici, nejde poznat. Tenhle soubor je XYZ LUT + matrix (typ X), ne přehozená matice.

`GetDeviceGammaRamp` může běžet v hlavním procesu. Úniky handle jsou u `WcsGetDefaultColorProfile`, `GetICMProfile`, `EnumICMProfiles`, `WcsGetUsePerUserProfiles` a také u `SetDeviceGammaRamp`. WCS se ptát řidčeji a v krátkém procesu. Rampu zapisovat jen při neshodě. Trvalou proxy frontu z `mscms.py` nekopírovat.

Výjimky procesů (etapa 6) jsou programy, které samy sahají na LUT: jiné kalibrátory, f.lux, `dccw.exe`, madVR, plus uživatelské výjimky. Nejsou to hry jako kategorie. Hlídají se procesy. Okna jen u madVR, pokud se k tomu dojde. Hotplug později přes `WM_DISPLAYCHANGE` a `QueryDisplayConfig`, ne poll oken.

Týdenní kvótu tokenů agent nevidí a neumí si ji sám hlídat. Držet jedno: jedna etapa na sezení, DisplayCAL otevírat jen na konkrétní funkci.

## Nástroje

Rustup 1.29.3, rustc/cargo 1.100.1, host `stable-x86_64-pc-windows-msvc`. `link.exe` bere rustc přes vswhere (VS 2022 Community a VS 18 Build Tools). Winget po Build Tools psal, ať se restartuje PC. Prázdný crate i etapa 1 se slinkovaly bez restartu. `PATH` pro cargo: `%USERPROFILE%\.cargo\bin`.
