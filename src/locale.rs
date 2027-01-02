//! English is the default interface language. Czech is an optional localization.
//! Language, display names, exceptions, profile choices and ignored displays live in
//! `%APPDATA%\Huerig\settings.json`.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Cs,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Cs => "cs",
        }
    }

    pub fn from_code(code: &str) -> Self {
        if code.eq_ignore_ascii_case("cs") {
            Self::Cs
        } else {
            Self::En
        }
    }

    pub fn native_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Cs => "Čeština",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TrayMode {
    #[default]
    Single,
    PerDisplay,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub names: HashMap<String, String>,
    #[serde(default)]
    pub exceptions: Vec<String>,
    #[serde(default)]
    pub profiles: HashMap<String, String>,
    #[serde(default)]
    pub run_at_startup: bool,
    #[serde(default)]
    pub tray_mode: TrayMode,
    #[serde(default)]
    pub tray_icons: HashMap<String, bool>,
    #[serde(default = "default_watch_seconds")]
    pub watch_seconds: u64,
    #[serde(default)]
    pub ignored: HashMap<String, bool>,
    #[serde(default)]
    pub phonebox_push: bool,
    #[serde(default = "default_phonebox_url")]
    pub phonebox_url: String,
    #[serde(default)]
    pub phonebox_verbose_green: bool,
    #[serde(default = "default_true")]
    pub phonebox_verbose_yellow: bool,
    #[serde(default = "default_true")]
    pub phonebox_verbose_red: bool,
    #[serde(default = "default_true")]
    pub tray_notifications: bool,
    #[serde(default = "default_true")]
    pub tray_notify_failed: bool,
    #[serde(default = "default_true")]
    pub tray_notify_fight: bool,
}

fn default_language() -> String {
    "en".to_string()
}

fn default_watch_seconds() -> u64 {
    5
}

fn default_phonebox_url() -> String {
    "http://127.0.0.1:8765/".to_string()
}

fn default_true() -> bool {
    true
}

impl Settings {
    pub fn lang(&self) -> Lang {
        Lang::from_code(&self.language)
    }

    pub fn set_lang(&mut self, lang: Lang) {
        self.language = lang.code().to_string();
    }

    pub fn first_run() -> Self {
        Self {
            language: "en".to_string(),
            names: HashMap::new(),
            exceptions: watch::default_exception_lines(),
            profiles: HashMap::new(),
            run_at_startup: false,
            tray_mode: TrayMode::Single,
            tray_icons: HashMap::new(),
            watch_seconds: default_watch_seconds(),
            ignored: HashMap::new(),
            phonebox_push: false,
            phonebox_url: default_phonebox_url(),
            phonebox_verbose_green: false,
            phonebox_verbose_yellow: true,
            phonebox_verbose_red: true,
            tray_notifications: true,
            tray_notify_failed: true,
            tray_notify_fight: true,
        }
    }

    pub fn tray_icon_on(&self, device_key: &str) -> bool {
        self.tray_icons.get(device_key).copied().unwrap_or(true)
    }

    pub fn display_ignored(&self, device_key: &str) -> bool {
        self.ignored.get(device_key).copied().unwrap_or(false)
    }

    pub fn watch_seconds(&self) -> u64 {
        usable_watch_seconds(self.watch_seconds)
    }

    pub fn phonebox_url(&self) -> String {
        usable_phonebox_url(&self.phonebox_url)
    }
}

pub fn usable_phonebox_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        default_phonebox_url()
    } else {
        trimmed.to_string()
    }
}

pub fn usable_watch_seconds(seconds: u64) -> u64 {
    if seconds == 0 || !interval_fits(seconds) {
        default_watch_seconds()
    } else {
        seconds
    }
}

pub fn interval_fits(seconds: u64) -> bool {
    std::time::Instant::now()
        .checked_add(std::time::Duration::from_secs(seconds))
        .is_some()
}

impl Default for Settings {
    fn default() -> Self {
        Self::first_run()
    }
}

pub fn settings_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Huerig").join("settings.json")
}

pub fn parse_settings(text: &str) -> Result<Settings, String> {
    serde_json::from_str(text).map_err(|error| format!("cannot read settings: {error}"))
}

pub struct LoadedSettings {
    pub settings: Settings,
    pub unreadable: Option<String>,
}

pub fn load_settings_checked() -> LoadedSettings {
    load_settings_from(&settings_path())
}

pub fn load_settings_from(path: &std::path::Path) -> LoadedSettings {
    if !path.is_file() {
        let settings = Settings::first_run();
        let _ = save_settings_to(path, &settings);
        return LoadedSettings {
            settings,
            unreadable: None,
        };
    }
    match fs::read_to_string(path) {
        Ok(text) => match parse_settings(&text) {
            Ok(mut settings) => {
                settings.watch_seconds = settings.watch_seconds();
                settings.phonebox_url = settings.phonebox_url();
                LoadedSettings {
                    settings,
                    unreadable: None,
                }
            }
            Err(error) => LoadedSettings {
                settings: Settings::first_run(),
                unreadable: Some(error),
            },
        },
        Err(error) => LoadedSettings {
            settings: Settings::first_run(),
            unreadable: Some(format!(
                "{}: {error}",
                text(Lang::En, "cannot read settings")
            )),
        },
    }
}

pub fn save_settings(settings: &Settings) -> Result<(), String> {
    save_settings_to(&settings_path(), settings)
}

pub fn keep_unreadable_settings(path: &std::path::Path) -> Result<(), String> {
    if !path.is_file() {
        return Ok(());
    }
    let bad = path.with_extension("json.bad");
    fs::copy(path, &bad)
        .map(|_| ())
        .map_err(|error| format!("cannot keep the unreadable settings: {error}"))
}

pub fn save_settings_to(path: &std::path::Path, settings: &Settings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            format!(
                "{}: {error}",
                text(settings.lang(), "cannot create the Huerig folder")
            )
        })?;
    }
    let body = serde_json::to_string_pretty(settings)
        .map_err(|error| format!("{}: {error}", text(settings.lang(), "cannot save settings")))?;
    let tmp = path.with_extension("json.tmp");
    {
        use std::io::Write;
        let mut file = fs::File::create(&tmp).map_err(|error| {
            format!("{}: {error}", text(settings.lang(), "cannot save settings"))
        })?;
        file.write_all(body.as_bytes()).map_err(|error| {
            format!("{}: {error}", text(settings.lang(), "cannot save settings"))
        })?;
        file.sync_all().map_err(|error| {
            format!("{}: {error}", text(settings.lang(), "cannot save settings"))
        })?;
    }
    replace_file(&tmp, path).map_err(|error| {
        let _ = fs::remove_file(&tmp);
        format!("{}: {error}", text(settings.lang(), "cannot save settings"))
    })
}

fn replace_file(from: &std::path::Path, to: &std::path::Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let from_wide: Vec<u16> = from
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let to_wide: Vec<u16> = to
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let ok = unsafe {
        MoveFileExW(
            from_wide.as_ptr(),
            to_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error().to_string())
    } else {
        Ok(())
    }
}

pub fn exceptions_text(exceptions: &[String]) -> String {
    exceptions.join("\n")
}

pub fn exceptions_from_text(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// Translate a known English interface string. Unknown text stays as it is.
pub fn text(lang: Lang, english: &str) -> &str {
    if lang == Lang::En {
        return english;
    }
    match english {
        "Refresh" => "Obnovit",
        "Settings" => "Nastavení",
        "The tray icon could not be created:" => {
            "Ikonu v oznamovací oblasti se nepodařilo založit:"
        }
        "Displays load with the window." => "Displeje se načtou s oknem.",
        "No attached display." => "Žádný připojený displej.",
        "primary" => "primární",
        "Identify" => "Identifikace",
        "Calibration" => "Kalibrace",
        "Windows profile" => "Profil ve Windows",
        "No profile is selected for this display." => "Profil toho displeje není vybraný.",
        "Open profile" => "Otevřít profil",
        "Load calibration" => "Nahrát kalibraci",
        "Restore Windows display profile" => "Obnovit profil displeje z Windows",
        "Assign profile in Windows display settings" => {
            "Přiřadit profil v nastavení displeje Windows"
        }
        "Ignore" => "Ignorovat",
        "This display is ignored." => "Tento displej je ignorovaný.",
        "Clears the profile chosen in Huerig and uses the profile Windows assigns to this display. Windows assignment does not change." => {
            "Smaže profil vybraný v Huerigu a použije profil, který má displej přiřazený ve Windows. Přiřazení ve Windows se tím nemění."
        }
        "No profile was chosen in Huerig for this display." => {
            "Pro tento displej není v Huerigu vybraný profil."
        }
        "Opens an ICC file and loads it in Huerig. Windows assignment does not change." => {
            "Otevře soubor ICC a načte ho v Huerigu. Přiřazení ve Windows se nemění."
        }
        "Writes this profile's calibration curve to the display once, only if it differs." => {
            "Jednou zapíše kalibrační křivku tohoto profilu do displeje, a jen když se liší."
        }
        "Installs this file and sets it as the Windows profile for this display." => {
            "Nainstaluje tento soubor a nastaví ho jako profil Windows pro tento displej."
        }
        "The profile for this display is not loaded." => "Profil toho displeje není načtený.",
        "Visual tests" => "Vizuální testy",
        "This is a visual verification test, not a measurement, not a permanent calibration change. To return to original settings, push the Restore calibration button." => {
            "Toto je vizuální ověřovací test, ne měření ani trvalá změna kalibrace. Pro návrat k původnímu nastavení stiskněte tlačítko Obnovit kalibraci."
        }
        "Advanced Color is on, so the ramp may not drive the picture." => {
            "Advanced Color je zapnuté, rampa obraz nemusí řídit."
        }
        "The test cannot start," => "Test nejde spustit,",
        "The profile has no 256-point calibration table." => {
            "Profil nemá tabulkovou kalibraci o 256 bodech."
        }
        "Remove calibration" => "Odebrat kalibraci",
        "Weak red" => "Oslabená červená",
        "Dimmed" => "Ztmavit",
        "Restore calibration" => "Obnovit kalibraci",
        "Temporarily shows the picture without the calibration curve, so you can compare it by eye." => {
            "Dočasně ukáže obraz bez kalibrační křivky, abyste rozdíl poznali očima."
        }
        "Temporarily pulls the red channel down, so a changed picture is easy to notice. Green and blue stay calibrated." => {
            "Dočasně stáhne červený kanál, aby byla změna obrazu snadno vidět. Zelená a modrá zůstanou kalibrované."
        }
        "Temporarily darkens the calibrated picture, so you can see that the curve changed." => {
            "Dočasně ztmaví kalibrovaný obraz, abyste poznali, že se křivka změnila."
        }
        "Puts the profile calibration back on this display." => {
            "Vrátí na tento displej kalibraci z profilu."
        }
        "Technical details" => "Technické podrobnosti",
        "Matches profile." => "Odpovídá profilu.",
        "Matches profile after 8-bit rounding." => "Odpovídá profilu po 8bitovém zaokrouhlení.",
        "Driver returns 8 bits only, but after rounding the calibration curve is considered matching." => {
            "Ovladač vrací jen 8 bitů, po zaokrouhlení se ale kalibrační křivka považuje za shodnou."
        }
        "Does not match profile!" => "Profil nesedí!",
        "Windows is using this profile" => "Windows tento profil používají",
        "Assignment is loading." => "Přiřazení se načítá.",
        "mode unknown" => "režim nejde zjistit",
        "GDI device" => "GDI zařízení",
        "missing" => "chybí",
        "Area" => "Plocha",
        "Path" => "Cesta",
        "Size" => "Velikost",
        "Calibration table" => "Kalibrační tabulka",
        "Largest difference after rounding" => "Největší rozdíl po zaokrouhlení",
        "Language" => "Jazyk",
        "Display names" => "Názvy displejů",
        "Leave a name empty to keep the name Windows reports." => {
            "Prázdný název ponechá jméno, které hlásí Windows."
        }
        "Custom name" => "Vlastní název",
        "Exceptions" => "Výjimky",
        "While a listed process is running, Huerig leaves the display in its current state and does not restore calibration.\nA line may end with reset, for example \"file.exe reset\". While that process is running, Huerig removes the calibration.\nWhen every listed process has exited, Huerig resumes watching and restoring calibration.\nWrite one process name per line." => {
            "Dokud běží některý z uvedených procesů, Huerig nechá displej v aktuálním stavu a kalibraci neobnovuje.\nŘádek může končit slovem reset, například \"file.exe reset\". Dokud běží některý takový proces, Huerig kalibraci resetuje na neutrální (efektivně stav bez kalibrace).\nAž skončí všechny uvedené procesy, Huerig kalibraci znovu hlídá a v případě potřeby obnovuje.\nZadávejte jeden název procesu na řádek."
        }
        "Mismatch:" => "Odchylka:",
        "Calibration loaded." => "Kalibrace nahrána.",
        "Add default processes" => "Přidat výchozí procesy",
        "Save" => "Uložit",
        "Cancel" => "Zrušit",
        "Open Huerig" => "Otevřít Huerig",
        "Open Windows display config" => "Otevřít nastavení obrazovky Windows",
        "Quit" => "Ukončit",
        "Calibration check interval (seconds)" => "Interval kontroly kalibrace (vteřiny)",
        "Run on Windows startup" => "Spouštět po startu Windows",
        "PhoneBox Pushed value widget support" => "Podpora widgetu PhoneBox Pushed value",
        "PhoneBox URL" => "PhoneBox URL",
        "Key" => "Klíč:",
        "Copy" => "Kopírovat",
        "Style: List" => "Styl: List",
        "Display verbose calibration status" => "Zobrazit podrobný stav kalibrace",
        "Green" => "Zelená",
        "Yellow" => "Žlutá",
        "Red" => "Červená",
        "Single status bar icon" => "Jedna ikona v oznamovací oblasti",
        "Per-display status bar icons" => "Ikona pro každý displej",
        "Show a status bar icon for this display" => {
            "Ukázat ikonu tohoto displeje v oznamovací oblasti"
        }
        "Status bar icons" => "Ikony v oznamovací oblasti",
        "off" => "vypnuto",
        "on, the ramp does not drive the picture" => "zapnuto, rampa obraz neřídí",
        "unknown" => "nejde zjistit",
        "Matches profile" => "Odpovídá profilu",
        "mismatch" => "neshoda",
        "match" => "shoda",
        "largest deviation" => "největší odchylka",
        "at point" => "v bodu",
        "Windows is using a different profile:" => "Windows používají jiný profil:",
        "No profile is assigned." => "Není přiřazený žádný profil.",
        "HDR is on, the ramp is not written." => "HDR je zapnuté, rampa se nezapisuje.",
        "the display changed, calibration was not written" => {
            "displej se změnil, kalibrace se nezapsala"
        }
        "the profile changed and cannot be read" => "profil se změnil a nejde přečíst",
        "the short process timed out" => "krátký proces vypršel",
        "profile dialog failed" => "dialog profilu selhal",
        "profile path is too long" => "cesta k profilu je příliš dlouhá",
        "Profile assignment was not confirmed" => "Přiřazení profilu nebylo potvrzeno",
        "the profile has more than one vcgt" => "profil má více než jednu vcgt",
        "Calibration not checked." => "Kalibrace ještě nebyla zkontrolována.",
        "Calibration applied." => "Kalibrace se používá.",
        "Calibrations applied." => "Kalibrace se používají.",
        "Calibration restored." => "Kalibrace byla vrácena.",
        "Calibrations restored." => "Kalibrace byly vráceny.",
        "No display has a loaded profile. Huerig is not checking the calibration." => {
            "Žádný displej nemá načtený profil. Huerig kalibraci nekontroluje."
        }
        "All displays are ignored. Huerig is not checking the calibration." => {
            "Všechny displeje jsou ignorované. Huerig kalibraci nekontroluje."
        }
        "Settings could not be read. Saving will replace the damaged file." => {
            "Nastavení nešlo přečíst. Uložení poškozený soubor nahradí."
        }
        "Calibration not applied, blocked by process:" => {
            "Kalibrace není použitá, blokuje ji proces:"
        }
        "Calibration not applied, blocked by processes:" => {
            "Kalibrace není použitá, blokují ji procesy:"
        }
        "Calibration not applied, blocked by exception:" => {
            "Kalibrace není použitá, blokuje ji výjimka:"
        }
        "Calibration not applied, blocked by exceptions:" => {
            "Kalibrace není použitá, blokují ji výjimky:"
        }
        "HDR enabled, calibration controlled by system." => {
            "HDR je zapnuté, kalibraci řídí systém."
        }
        "HDR enabled, calibrations controlled by system." => {
            "HDR je zapnuté, kalibrace řídí systém."
        }
        "Advanced Color enabled, calibration controlled by system." => {
            "Advanced Color je zapnuté, kalibraci řídí systém."
        }
        "Advanced Color enabled, calibrations controlled by system." => {
            "Advanced Color je zapnuté, kalibrace řídí systém."
        }
        "calibration controlled by system." => "kalibraci řídí systém.",
        "calibrations controlled by system." => "kalibrace řídí systém.",
        "HDR enabled on" => "HDR je zapnuté na",
        "Advanced Color enabled on" => "Advanced Color je zapnuté na",
        "and" => "a",
        "profile selected, assignment does not change by itself" => {
            "profil je vybraný, přiřazení se samo nemění"
        }
        "profile choice was cancelled" => "výběr profilu byl zrušen",
        "the test cannot start," => "test nejde spustit,",
        "profile is not loaded" => "profil není načtený",
        "Calibration already matches, nothing was written." => {
            "Kalibrace byla správná, znovu se nezapisovala."
        }
        "No visual test applied." => "Neprobíhá žádný vizuální test.",
        "Visual test ON: Display image in default, calibration not loaded." => {
            "Probíhá vizuální test: Obraz je výchozí, kalibrace není nahraná."
        }
        "Visual test ON: Red channel tuned down, calibration shifted on purpose." => {
            "Probíhá vizuální test: Červený kanál je oslabený, kalibrace je záměrně posunutá."
        }
        "Visual test ON: Image dimmed, calibration shifted on purpose." => {
            "Probíhá vizuální test: Obraz je ztmavený, kalibrace je záměrně posunutá."
        }
        "saved profile is missing:" => "uložený profil chybí:",
        "vcgt is a formula, the ramp is not compared" => "vcgt je vzorec, rampu s ním nesrovnávám",
        "the profile has no vcgt" => "v profilu není vcgt",
        "vcgt does not have 256 points, Windows keeps a 256-point ramp" => {
            "vcgt nemá 256 bodů, Windows drží rampu o 256 bodech"
        }
        "the vcgt table has no channel" => "tabulka vcgt nemá žádný kanál",
        "cannot create the Huerig folder" => "složku Huerig nejde založit",
        "cannot save settings" => "nastavení nejde uložit",
        "cannot read settings" => "nastavení nejde přečíst",
        "cannot enable per-user profiles" => "uživatelské profily nejdou zapnout",
        "a different profile with this file name is already installed" => {
            "profil se stejným názvem souboru už je nainstalovaný a má jiný obsah"
        }
        "installed profile does not match the selected file" => {
            "nainstalovaný profil neodpovídá vybranému souboru"
        }
        "cannot keep the unreadable settings" => "poškozené nastavení nejde odložit",
        "the profile file is too large" => "soubor profilu je příliš velký",
        "EnumDisplayMonitors failed" => "EnumDisplayMonitors selhalo",
        "cannot write the startup entry" => "položku spuštění nejde zapsat",
        "cannot remove the startup entry" => "položku spuštění nejde smazat",
        "cannot open the startup key" => "klíč spuštění nejde otevřít",
        "cannot read the icon" => "ikonu nejde přečíst",
        "table" => "tabulka",
        "formula" => "vzorec",
        "not in the profile" => "v profilu není",
        "channel" => "kanál",
        "channels" => "kanály",
        "point" => "bod",
        "points" => "body",
        "bits per point" => "bitů na bod",
        "point differs" => "bod se liší",
        "points differ" => "body se liší",
        "ICC profiles" => "Profily ICC",
        "bit" => "bitů",
        "the file is shorter than an ICC header" => "soubor je kratší než hlavička ICC",
        "missing acsp signature, the file is not an ICC profile" => {
            "chybí podpis acsp, soubor není ICC profil"
        }
        "the tag table is truncated" => "tabulka tagů je useknutá",
        "tag offset overflowed" => "posun tagu přetekl",
        "(profile has no description)" => "(profil nemá popis)",
        "description tag is truncated" => "tag popisu je useknutý",
        "description text runs past the end of the tag" => "text popisu sahá za konec tagu",
        "vcgt tag is truncated" => "tag vcgt je useknutý",
        "vcgt formula is truncated" => "vzorec vcgt je useknutý",
        "vcgt table is truncated" => "tabulka vcgt je useknutá",
        "vcgt samples run past the end of the tag" => "vzorky vcgt sahají za konec tagu",
        "after the write the ramp still does not match vcgt" => {
            "po zápisu rampa pořád nesedí na vcgt"
        }
        "Calibration could not be loaded" => "Kalibraci se nepodařilo nahrát",
        "Unable to load color calibration for display {}." => "Nelze nahrát kalibraci displeje {}.",
        "Calibration keeps changing" => "Kalibrace se opakovaně mění",
        "The calibration of {} was restored three times in one minute. Something else is probably repeatedly changing the calibration." => {
            "Kalibrace displeje {} byla nahrána třikrát za poslední minutu, něco jiného ji však opakovaně mění."
        }
        "This is a sample tray notification." => "Toto je ukázkové oznámení.",
        "Tray notifications" => "Systémová oznámení",
        "Enable tray notifications" => "Zapnout systémová oznámení",
        "Notify when calibration cannot be loaded" => "Upozornit, když kalibraci nelze nahrát",
        "Notify when calibration keeps changing" => "Upozornit, když se kalibrace opakovaně mění",
        "Show sample notification" => "Zobrazit ukázkové upozornění",
        "after the write the linear ramp does not match" => "po zápisu lineární rampa nesedí",
        "after the write the test ramp does not match" => "po zápisu testovací rampa nesedí",
        "missing device key, the choice is not saved" => "chybí device key, volba se neuloží",
        "cannot save the profile choice" => "volbu profilu nejde uložit",
        "missing device key or profile path" => "chybí device key nebo cesta k profilu",
        "missing device key" => "chybí device key",
        "profile file does not exist" => "soubor profilu neexistuje",
        "profile file name cannot be used" => "název souboru profilu nejde použít",
        "the short process returned no result" => "krátký proces nevrátil výsledek",
        "cannot find huerig.exe" => "nejde najít huerig.exe",
        "the short process could not start" => "krátký proces nešel spustit",
        "cannot read the file" => "soubor nejde přečíst",
        "cannot read the process list" => "seznam procesů nejde přečíst",
        "cannot read the profile" => "profil nejde přečíst",
        "cannot open DC for" => "DC nejde otevřít pro",
        "Profile install failed" => "Instalace profilu selhala",
        "Profile assignment failed" => "Přiřazení profilu selhalo",
        "assigned profile query failed" => "Dotaz na přiřazený profil selhal",
        "cannot read the profile scope" => "nejde zjistit rozsah profilů",
        "unknown process reply:" => "neznámá odpověď procesu:",
        "header says" => "hlavička říká",
        "description type is" => "popis má typ",
        "vcgt type is" => "vcgt má typ",
        "unknown vcgt kind" => "neznámý druh vcgt",
        "assigned profile" => "přiřazený profil",
        "ICC:" => "ICC:",
        "File:" => "Soubor:",
        _ => english,
    }
}

/// Translate a stored English status, including a few prefixes that carry a name.
pub fn say(lang: Lang, english: &str) -> String {
    let exact = text(lang, english);
    if exact != english || lang == Lang::En {
        return exact.to_string();
    }
    if let Some(rest) = english.strip_prefix("Calibration is not fully applied. ")
        && rest.ends_with(" display mismatch.")
        && !rest.contains(',')
    {
        return "Některý z displejů není správně kalibrován.".to_string();
    }
    const PREFIXES: &[(&str, &str)] = &[
        (
            "Calibration not applied, blocked by processes: ",
            "Kalibrace není použitá, blokují ji procesy: ",
        ),
        (
            "Calibration not applied, blocked by process: ",
            "Kalibrace není použitá, blokuje ji proces: ",
        ),
        (
            "Calibration not applied, blocked by exceptions: ",
            "Kalibrace není použitá, blokují ji výjimky: ",
        ),
        (
            "Calibration not applied, blocked by exception: ",
            "Kalibrace není použitá, blokuje ji výjimka: ",
        ),
        ("HDR enabled on ", "HDR je zapnuté na "),
        (
            "Advanced Color enabled on ",
            "Advanced Color je zapnuté na ",
        ),
        (
            "Windows is using a different profile: ",
            "Windows používají jiný profil: ",
        ),
        ("saved profile is missing: ", "uložený profil chybí: "),
        ("the test cannot start, ", "test nejde spustit, "),
        (
            "Windows is using this profile. ",
            "Windows tento profil používají. ",
        ),
        (
            "The tray icon could not be created: ",
            "Ikonu v oznamovací oblasti se nepodařilo založit: ",
        ),
        ("cannot read the file: ", "soubor nejde přečíst: "),
        (
            "cannot create the Huerig folder: ",
            "složku Huerig nejde založit: ",
        ),
        ("cannot save settings: ", "nastavení nejde uložit: "),
        ("cannot read settings: ", "nastavení nejde přečíst: "),
        (
            "cannot save the profile choice: ",
            "volbu profilu nejde uložit: ",
        ),
        ("cannot find huerig.exe: ", "nejde najít huerig.exe: "),
        (
            "the short process could not start: ",
            "krátký proces nešel spustit: ",
        ),
        ("cannot read the profile: ", "profil nejde přečíst: "),
        ("cannot open DC for ", "DC nejde otevřít pro "),
        ("Profile install failed ", "Instalace profilu selhala "),
        ("Profile assignment failed ", "Přiřazení profilu selhalo "),
        (
            "assigned profile query failed ",
            "Dotaz na přiřazený profil selhal ",
        ),
        (
            "cannot read the profile scope ",
            "nejde zjistit rozsah profilů ",
        ),
        (
            "cannot enable per-user profiles ",
            "uživatelské profily nejdou zapnout ",
        ),
        (
            "a different profile with this file name is already installed ",
            "profil se stejným názvem souboru už je nainstalovaný a má jiný obsah ",
        ),
        (
            "EnumDisplayMonitors failed ",
            "EnumDisplayMonitors selhalo ",
        ),
        (
            "cannot keep the unreadable settings: ",
            "poškozené nastavení nejde odložit: ",
        ),
        (
            "the profile file is too large ",
            "soubor profilu je příliš velký ",
        ),
        ("unknown process reply: ", "neznámá odpověď procesu: "),
        ("header says ", "hlavička říká "),
        (
            "cannot read the process list ",
            "seznam procesů nejde přečíst ",
        ),
        ("profile dialog failed ", "dialog profilu selhal "),
        ("settings saved, ", "nastavení je uložené, "),
        (
            "Calibration is not fully applied. ",
            "Kalibrace není použitá úplně. ",
        ),
        ("SetDeviceGammaRamp for ", "SetDeviceGammaRamp pro "),
        ("GetDeviceGammaRamp for ", "GetDeviceGammaRamp pro "),
        ("assigned profile ", "přiřazený profil "),
        ("tag ", "tag "),
        ("description type is ", "popis má typ "),
        ("vcgt type is ", "vcgt má typ "),
        ("unknown vcgt kind ", "neznámý druh vcgt "),
        ("ICC: ", "ICC: "),
        ("File: ", "Soubor: "),
    ];
    for (english_prefix, czech_prefix) in PREFIXES {
        if let Some(rest) = english.strip_prefix(english_prefix) {
            let rest = say(lang, rest)
                .replace(
                    "calibration controlled by system.",
                    text(lang, "calibration controlled by system."),
                )
                .replace(
                    "calibrations controlled by system.",
                    text(lang, "calibrations controlled by system."),
                )
                .replace(" and ", " a ")
                .replace(" display mismatch", " neshoda displeje")
                .replace(" display not checked.", " displej nezkontrolován.")
                .replace(" not checked.", " nezkontrolováno.");
            return format!("{czech_prefix}{rest}");
        }
    }
    english
        .replace(
            "display identity is missing or not unique",
            "identita displeje chybí nebo není jedinečná",
        )
        .replace(
            "cannot read the ramp, reset skipped",
            "rampu nejde přečíst, reset se přeskočil",
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn czech_is_optional_and_english_is_default() {
        let settings = parse_settings(
            r#"{"language":"cs","names":{"DISPLAY\\GSM\\0002":"Desk"},"exceptions":["flux.exe"],"profiles":{}}"#,
        )
        .expect("json");
        assert_eq!(settings.lang(), Lang::Cs);
        assert_eq!(
            settings.names.get("DISPLAY\\GSM\\0002").map(String::as_str),
            Some("Desk")
        );
        assert_eq!(Settings::first_run().lang(), Lang::En);
        assert!(!Settings::first_run().run_at_startup);
        assert_eq!(Settings::first_run().tray_mode, TrayMode::Single);
        assert_eq!(Settings::first_run().watch_seconds(), 5);
        assert!(Settings::first_run().tray_icon_on("DISPLAY\\GSM\\0002"));
        assert!(!Settings::first_run().display_ignored("DISPLAY\\GSM\\0002"));
        assert!(!Settings::first_run().phonebox_push);
        assert_eq!(
            Settings::first_run().phonebox_url(),
            "http://127.0.0.1:8765/"
        );
        assert!(!Settings::first_run().phonebox_verbose_green);
        assert!(Settings::first_run().phonebox_verbose_yellow);
        assert!(Settings::first_run().phonebox_verbose_red);
        assert!(Settings::first_run().tray_notifications);
        assert!(Settings::first_run().tray_notify_failed);
        assert!(Settings::first_run().tray_notify_fight);
        let loaded = parse_settings(r#"{"language":"en"}"#).expect("defaults");
        assert!(!loaded.phonebox_push);
        assert_eq!(loaded.phonebox_url(), "http://127.0.0.1:8765/");
        assert!(!loaded.phonebox_verbose_green);
        assert!(loaded.phonebox_verbose_yellow);
        assert!(loaded.phonebox_verbose_red);
        assert!(loaded.tray_notifications);
        assert!(loaded.tray_notify_failed);
        assert!(loaded.tray_notify_fight);
        assert!(!loaded.display_ignored("DISPLAY\\GSM\\0002"));
        assert!(!loaded.run_at_startup);
        assert_eq!(loaded.tray_mode, TrayMode::Single);
        assert_eq!(loaded.watch_seconds(), 5);
        assert_eq!(usable_watch_seconds(0), 5);
        assert_eq!(usable_watch_seconds(12), 12);
        assert_eq!(usable_watch_seconds(u64::MAX), 5);
        assert_eq!(text(Lang::Cs, "Settings"), "Nastavení");
        assert_eq!(text(Lang::En, "Settings"), "Settings");
        assert_eq!(text(Lang::Cs, "Style: List"), "Styl: List");
        assert_eq!(
            say(
                Lang::Cs,
                "Calibration is not fully applied. 1 display mismatch."
            ),
            "Některý z displejů není správně kalibrován."
        );
        assert_eq!(text(Lang::Cs, "Matches profile"), "Odpovídá profilu");
        assert_eq!(text(Lang::Cs, "Matches profile."), "Odpovídá profilu.");
        assert_eq!(
            text(Lang::Cs, "Calibration could not be loaded"),
            "Kalibraci se nepodařilo nahrát"
        );
        assert_eq!(
            text(Lang::Cs, "Unable to load color calibration for display {}."),
            "Nelze nahrát kalibraci displeje {}."
        );
        assert_eq!(
            text(Lang::Cs, "Calibration keeps changing"),
            "Kalibrace se opakovaně mění"
        );
        assert_eq!(
            text(
                Lang::Cs,
                "The calibration of {} was restored three times in one minute. Something else is probably repeatedly changing the calibration."
            ),
            "Kalibrace displeje {} byla nahrána třikrát za poslední minutu, něco jiného ji však opakovaně mění."
        );
        assert_eq!(
            text(Lang::Cs, "This is a sample tray notification."),
            "Toto je ukázkové oznámení."
        );
        assert_eq!(text(Lang::Cs, "Tray notifications"), "Systémová oznámení");
        assert_eq!(
            text(Lang::Cs, "Enable tray notifications"),
            "Zapnout systémová oznámení"
        );
        assert_eq!(
            text(Lang::Cs, "Notify when calibration cannot be loaded"),
            "Upozornit, když kalibraci nelze nahrát"
        );
        assert_eq!(
            text(Lang::Cs, "Notify when calibration keeps changing"),
            "Upozornit, když se kalibrace opakovaně mění"
        );
        assert_eq!(
            text(Lang::Cs, "Show sample notification"),
            "Zobrazit ukázkové upozornění"
        );
        assert!(
            Settings::first_run()
                .exceptions
                .iter()
                .any(|name| name == "flux.exe")
        );
    }

    #[test]
    fn damaged_json_is_unreadable_and_missing_file_is_first_run() {
        let dir = std::env::temp_dir().join(format!("huerig-settings-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let missing = dir.join("missing.json");
        let _ = fs::remove_file(&missing);
        let first = load_settings_from(&missing);
        assert!(first.unreadable.is_none());
        assert_eq!(first.settings.watch_seconds(), 5);
        let damaged = dir.join("damaged.json");
        fs::write(&damaged, "{not json").expect("write");
        let loaded = load_settings_from(&damaged);
        assert!(loaded.unreadable.is_some());
        let kept = fs::read_to_string(&damaged).expect("kept");
        assert_eq!(kept, "{not json");
        let _ = fs::remove_file(&missing);
        let _ = fs::remove_file(&damaged);
        let _ = fs::remove_dir(&dir);
    }
}
