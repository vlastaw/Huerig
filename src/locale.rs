//! English is the default interface language. Czech is an optional localization.
//! Language, display names, exceptions and profile choices live in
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
}

fn default_language() -> String {
    "en".to_string()
}

fn default_watch_seconds() -> u64 {
    5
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
        }
    }

    pub fn tray_icon_on(&self, device_key: &str) -> bool {
        self.tray_icons.get(device_key).copied().unwrap_or(true)
    }

    pub fn watch_seconds(&self) -> u64 {
        if self.watch_seconds == 0 {
            default_watch_seconds()
        } else {
            self.watch_seconds
        }
    }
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

pub fn load_settings() -> Settings {
    let path = settings_path();
    if !path.is_file() {
        let settings = Settings::first_run();
        let _ = save_settings(&settings);
        return settings;
    }
    fs::read_to_string(&path)
        .ok()
        .and_then(|text| parse_settings(&text).ok())
        .unwrap_or_else(Settings::first_run)
}

pub fn save_settings(settings: &Settings) -> Result<(), String> {
    let path = settings_path();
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
    fs::write(&path, body)
        .map_err(|error| format!("{}: {error}", text(settings.lang(), "cannot save settings")))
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
        "Assign profile in Windows display settings" => {
            "Přiřadit profil v nastavení displeje Windows"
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
            "Toto je vizuální ověřovací test, ne měření a ne trvalá změna kalibrace. Pro návrat k původnímu nastavení stiskněte tlačítko Obnovit kalibraci."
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
        "Dimmed." => "Ztmavit.",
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
        "Matches profile." => "Profil sedí.",
        "Matches profile after 8-bit rounding." => "Profil sedí po 8bitovém zaokrouhlení.",
        "Driver returns 8 bits only, but after rounding the calibration curve is considered matching." => {
            "Ovladač vrací jen 8 bitů, po zaokrouhlení se ale kalibrační křivka považuje za shodnou."
        }
        "Does not match profile!" => "Profil nesedí!",
        "Windows is using this profile" => "Windows používají tento profil",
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
        "While a listed process is running, Huerig leaves the display ramp alone. A line ending with reset sets the image without calibration until that process exits. Write one process name per line." => {
            "Dokud běží uvedený proces, Huerig rampu displeje nepřepisuje. Řádek končící reset nastaví po dobu běhu procesu obraz bez kalibrace. Jeden název procesu na řádek."
        }
        "Mismatch:" => "Neshoda:",
        "Calibration loaded." => "Kalibrace nahrána.",
        "Add default processes" => "Přidat výchozí procesy",
        "Save" => "Uložit",
        "Cancel" => "Zrušit",
        "Open Huerig" => "Otevřít Huerig",
        "Open Windows display config" => "Otevřít nastavení obrazovky Windows",
        "Quit" => "Ukončit",
        "Calibration check interval (seconds)" => "Interval kontroly kalibrace (vteřiny)",
        "Run on Windows startup" => "Spouštět po startu Windows",
        "Single status bar icon" => "Jedna ikona v oznamovací oblasti",
        "Per-display status bar icons" => "Ikona pro každý displej",
        "Show a status bar icon for this display" => {
            "Ukázat ikonu tohoto displeje v oznamovací oblasti"
        }
        "Status bar icons" => "Ikony v oznamovací oblasti",
        "off" => "vypnuto",
        "on, the ramp does not drive the picture" => "zapnuto, rampa obraz neřídí",
        "unknown" => "nejde zjistit",
        "Matches profile" => "Profil sedí",
        "mismatch" => "neshoda",
        "match" => "shoda",
        "largest deviation" => "největší odchylka",
        "at point" => "v bodu",
        "Windows is using a different profile:" => "Windows používají jiný profil:",
        "No profile is assigned." => "Není přiřazený žádný profil.",
        "Calibration not checked." => "Kalibrace ještě nebyla zkontrolována.",
        "Calibration applied." => "Kalibrace je použitá.",
        "Calibrations applied." => "Kalibrace jsou použité.",
        "Calibration restored." => "Kalibrace byla vrácena.",
        "Calibrations restored." => "Kalibrace byly vráceny.",
        "No display has a loaded profile. Huerig is not checking the calibration." => {
            "Žádný displej nemá načtený profil. Huerig kalibraci nekontroluje."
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
            "Kalibrace už sedí, zápis se neprovedl."
        }
        "No visual test applied." => "Žádný vizuální test neběží.",
        "Visual test ON: Display image in default, calibration not loaded." => {
            "Vizuální test ZAPNUTÝ: Obraz je výchozí, kalibrace není nahraná."
        }
        "Visual test ON: Red channel tuned down, calibration shifted on purpose." => {
            "Vizuální test ZAPNUTÝ: Červený kanál je oslabený, kalibrace je záměrně posunutá."
        }
        "Visual test ON: Image dimmed, calibration shifted on purpose." => {
            "Vizuální test ZAPNUTÝ: Obraz je ztmavený, kalibrace je záměrně posunutá."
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
            "Windows používají tento profil. ",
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
        ("unknown process reply: ", "neznámá odpověď procesu: "),
        ("header says ", "hlavička říká "),
        (
            "cannot read the process list ",
            "seznam procesů nejde přečíst ",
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
            let rest = rest
                .replace(
                    "calibration controlled by system.",
                    text(lang, "calibration controlled by system."),
                )
                .replace(
                    "calibrations controlled by system.",
                    text(lang, "calibrations controlled by system."),
                )
                .replace(" and ", " a ");
            return format!("{czech_prefix}{rest}");
        }
    }
    english.to_string()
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
        let loaded = parse_settings(r#"{"language":"en"}"#).expect("defaults");
        assert!(!loaded.run_at_startup);
        assert_eq!(loaded.tray_mode, TrayMode::Single);
        assert_eq!(loaded.watch_seconds(), 5);
        assert_eq!(text(Lang::Cs, "Settings"), "Nastavení");
        assert_eq!(text(Lang::En, "Settings"), "Settings");
        assert!(
            Settings::first_run()
                .exceptions
                .iter()
                .any(|name| name == "flux.exe")
        );
    }
}
