//! PhoneBox client. Huerig only posts display status; PhoneBox is not queried.

use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use crate::locale::{self, Lang};
use crate::ui::{self, BoundDisplay, StatusTone};

/// PhoneBox key for the watched-display list.
pub const DISPLAYS_KEY: &str = "huerig.displays";
/// Default local PhoneBox address.
#[cfg(test)]
pub const DEFAULT_URL: &str = "http://127.0.0.1:8765/";
const TIMEOUT: Duration = Duration::from_secs(2);
const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);

/// Which calibration tones also send the longer status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerboseStatus {
    pub green: bool,
    pub yellow: bool,
    pub red: bool,
}

impl Default for VerboseStatus {
    fn default() -> Self {
        Self {
            green: false,
            yellow: true,
            red: true,
        }
    }
}

impl VerboseStatus {
    fn sends_detail(self, tone: StatusTone) -> bool {
        match tone {
            StatusTone::Good => self.green,
            StatusTone::Warn => self.yellow,
            StatusTone::Bad => self.red,
        }
    }
}

/// JSON body for the Pushed value list widget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DisplaysPayload {
    pub title: String,
    pub items: Vec<DisplayItem>,
}

/// One row in the PhoneBox list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DisplayItem {
    pub label: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
}

/// HTTP client for the local PhoneBox webhook API.
#[derive(Debug, Clone)]
pub struct Client {
    base_url: String,
    http: reqwest::Client,
}

impl Client {
    /// Build a client for `base_url`. The timeout is short so a missing PhoneBox cannot stall Huerig.
    pub fn new(base_url: &str) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .build()
            .map_err(|error| format!("PhoneBox client failed: {error}"))?;
        Ok(Self {
            base_url: locale::usable_phonebox_url(base_url),
            http,
        })
    }

    /// POST one value. `ttl` is seconds until PhoneBox drops the key.
    pub async fn push(&self, key: &str, value: &Value, ttl: Option<u64>) -> Result<(), String> {
        let mut url = endpoint(&self.base_url, &format!("api/push/{key}"));
        if let Some(ttl) = ttl {
            url = format!("{url}?ttl={ttl}");
        }
        self.send(self.http.post(url).json(value)).await
    }

    /// POST a PhoneBox notification.
    #[expect(
        dead_code,
        reason = "prepared PhoneBox client API; the display list does not send notifications yet"
    )]
    pub async fn notify(&self, title: &str, text: &str, level: Option<&str>) -> Result<(), String> {
        let mut body = json!({
            "title": title,
            "text": text,
        });
        if let Some(level) = level {
            body["level"] = Value::String(level.to_string());
        }
        let url = endpoint(&self.base_url, "api/notify");
        self.send(self.http.post(url).json(&body)).await
    }

    /// DELETE one pushed key.
    pub async fn delete(&self, key: &str) -> Result<(), String> {
        let url = endpoint(&self.base_url, &format!("api/push/{key}"));
        self.send(self.http.delete(url)).await
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<(), String> {
        let response = request
            .send()
            .await
            .map_err(|error| format!("PhoneBox request failed: {error}"))?;
        let status = response.status();
        if status.is_success() {
            Ok(())
        } else {
            Err(format!("PhoneBox returned HTTP {status}"))
        }
    }
}

enum Job {
    Push { url: String, body: Value },
    Delete { url: String },
    Stop,
}

enum Outcome {
    PushOk { url: String, body: String },
    PushFailed,
}

/// Background sender. HTTP runs off the tray and UI threads.
pub struct Pusher {
    tx: Sender<Job>,
    rx: Option<mpsc::Receiver<Job>>,
    outcome_tx: Sender<Outcome>,
    outcomes: mpsc::Receiver<Outcome>,
    worker: Option<JoinHandle<()>>,
    last_ok: Option<(String, String)>,
    in_flight: Option<(String, String)>,
    last_failed: bool,
    was_enabled: bool,
}

impl Pusher {
    /// Prepare a pusher. The worker starts on the first enabled send.
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel();
        let (outcome_tx, outcomes) = mpsc::channel();
        Self {
            tx,
            rx: Some(rx),
            outcome_tx,
            outcomes,
            worker: None,
            last_ok: None,
            in_flight: None,
            last_failed: false,
            was_enabled: false,
        }
    }

    fn ensure_worker(&mut self) {
        if self.worker.is_some() {
            return;
        }
        let Some(rx) = self.rx.take() else {
            return;
        };
        let outcome_tx = self.outcome_tx.clone();
        self.worker = thread::Builder::new()
            .name("huerig-phonebox".to_string())
            .spawn(move || worker_loop(rx, outcome_tx))
            .ok();
        if self.worker.is_none() {
            eprintln!("PhoneBox worker thread failed to start");
        }
    }

    fn poll(&mut self) {
        while let Ok(outcome) = self.outcomes.try_recv() {
            match outcome {
                Outcome::PushOk { url, body } => {
                    self.last_ok = Some((url, body));
                    self.in_flight = None;
                    self.last_failed = false;
                }
                Outcome::PushFailed => {
                    self.last_ok = None;
                    self.in_flight = None;
                    self.last_failed = true;
                }
            }
        }
    }

    /// Queue a full display list when support is on and the payload or URL changed.
    pub fn offer(&mut self, enabled: bool, url: &str, payload: &DisplaysPayload) {
        if !enabled {
            if self.was_enabled {
                self.queue_delete(url);
            }
            self.was_enabled = false;
            self.last_ok = None;
            self.last_failed = false;
            return;
        }
        self.was_enabled = true;
        self.ensure_worker();
        self.poll();
        let url = locale::usable_phonebox_url(url);
        let body = match serde_json::to_value(payload) {
            Ok(body) => body,
            Err(error) => {
                eprintln!("PhoneBox payload failed: {error}");
                return;
            }
        };
        let encoded = body.to_string();
        let same = self
            .last_ok
            .as_ref()
            .is_some_and(|(last_url, last_body)| last_url == &url && last_body == &encoded);
        if same && !self.last_failed {
            return;
        }
        if self
            .in_flight
            .as_ref()
            .is_some_and(|(flight_url, flight_body)| flight_url == &url && flight_body == &encoded)
        {
            return;
        }
        if self
            .tx
            .send(Job::Push {
                url: url.clone(),
                body,
            })
            .is_err()
        {
            eprintln!("PhoneBox worker is not running");
            self.last_failed = true;
            return;
        }
        self.in_flight = Some((url, encoded));
    }

    /// DELETE the display key, then stop the worker. Failures are ignored.
    pub fn shutdown(&mut self, enabled: bool, url: &str) {
        if enabled || self.was_enabled {
            self.ensure_worker();
            self.queue_delete(url);
        }
        if self.worker.is_some() {
            let _ = self.tx.send(Job::Stop);
        }
        if let Some(worker) = self.worker.take() {
            let started = std::time::Instant::now();
            while !worker.is_finished() && started.elapsed() < SHUTDOWN_WAIT {
                thread::sleep(Duration::from_millis(20));
            }
        }
    }

    fn queue_delete(&self, url: &str) {
        let url = locale::usable_phonebox_url(url);
        if self.tx.send(Job::Delete { url }).is_err() {
            eprintln!("PhoneBox worker is not running");
        }
    }
}

/// Build the PhoneBox list from the same titles and calibration verdicts as the window.
pub fn displays_payload(
    displays: &[BoundDisplay],
    ignored: &std::collections::HashMap<String, bool>,
    names: &std::collections::HashMap<String, String>,
    visual_tests: &std::collections::HashMap<String, crate::displays::VisualTest>,
    lang: Lang,
    verbose: VerboseStatus,
) -> DisplaysPayload {
    let mut items = Vec::new();
    for display in displays {
        let key = &display.status.listed.device_key;
        if ignored.get(key).copied().unwrap_or(false) {
            continue;
        }
        let visual = visual_tests.get(key).copied();
        let (status, tone) = ui::calibration_status_brief(display, visual, lang);
        // value and level stay English: they are the PhoneBox widget contract.
        // Localized calibration text goes on the verbose second line.
        let (value, level) = match tone {
            StatusTone::Good => ("OK", "ok"),
            StatusTone::Warn => ("Warning", "warn"),
            StatusTone::Bad => ("Failed", "error"),
        };
        items.push(DisplayItem {
            label: ui::display_title(&display.status.listed, names),
            value: value.to_string(),
            level: Some(level.to_string()),
        });
        if verbose.sends_detail(tone) {
            items.push(DisplayItem {
                label: status,
                value: String::new(),
                level: None,
            });
        }
    }
    DisplaysPayload {
        title: "Huerig".to_string(),
        items,
    }
}

fn endpoint(base_url: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base_url.trim().trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

fn worker_loop(rx: mpsc::Receiver<Job>, outcomes: Sender<Outcome>) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("PhoneBox runtime failed: {error}");
            return;
        }
    };
    loop {
        match rx.recv() {
            Ok(Job::Push { url, body }) => {
                let encoded = body.to_string();
                match runtime.block_on(push_displays(&url, &body)) {
                    Ok(()) => {
                        let _ = outcomes.send(Outcome::PushOk { url, body: encoded });
                    }
                    Err(error) => {
                        eprintln!("{error}");
                        let _ = outcomes.send(Outcome::PushFailed);
                    }
                }
            }
            Ok(Job::Delete { url }) => {
                if let Err(error) = runtime.block_on(delete_displays(&url)) {
                    eprintln!("{error}");
                }
            }
            Ok(Job::Stop) | Err(_) => break,
        }
    }
}

async fn push_displays(url: &str, body: &Value) -> Result<(), String> {
    Client::new(url)?.push(DISPLAYS_KEY, body, None).await
}

async fn delete_displays(url: &str) -> Result<(), String> {
    Client::new(url)?.delete(DISPLAYS_KEY).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::displays::{AdvancedColor, DisplayStatus, ListedDisplay, RampVerdict};
    use crate::icc::{ProfileInfo, Vcgt};
    use crate::wcs::Association;
    use std::collections::HashMap;

    fn table_vcgt() -> Vcgt {
        Vcgt::Table {
            channels: 3,
            entry_count: 256,
            entry_size: 2,
            samples: vec![vec![0; 256], vec![0; 256], vec![0; 256]],
        }
    }

    fn display(name: &str, key: &str, ramp: RampVerdict) -> BoundDisplay {
        BoundDisplay {
            status: DisplayStatus {
                listed: ListedDisplay {
                    name: name.to_string(),
                    gdi_device: r"\\.\DISPLAY1".to_string(),
                    device_key: key.to_string(),
                    primary: true,
                    left: 0,
                    top: 0,
                    width: 3840,
                    height: 2160,
                    work_left: 0,
                    work_top: 0,
                    work_width: 3840,
                    work_height: 2080,
                    mode_width: 3840,
                    mode_height: 2160,
                    bits_per_channel: 8,
                    refresh_hz: 60,
                },
                advanced_color: AdvancedColor::Off,
                ramp,
            },
            profile: Some(Ok(ProfileInfo {
                path: format!(r"C:\Windows\System32\spool\drivers\color\{name}.icm"),
                byte_len: 1,
                profile_id: [0; 16],
                description: name.to_string(),
                vcgt: table_vcgt(),
            })),
            working_path: None,
            choice_note: None,
            association: Some(Association::None),
        }
    }

    #[test]
    fn payload_skips_ignored_and_keeps_calibration_lines() {
        let displays = vec![
            display("Ignored panel", "DISPLAY\\IGN\\0001", RampVerdict::Match),
            display("Green panel", "DISPLAY\\OK\\0002", RampVerdict::Match),
            display(
                "Yellow panel",
                "DISPLAY\\WARN\\0003",
                RampVerdict::Skipped("profile is not loaded".to_string()),
            ),
            display(
                "Red panel",
                "DISPLAY\\BAD\\0004",
                RampVerdict::Mismatch {
                    channels: [crate::displays::ChannelMismatch {
                        differing: 1,
                        max_abs: 12,
                        max_at: 10,
                    }; 3],
                },
            ),
        ];
        let mut ignored = HashMap::new();
        ignored.insert("DISPLAY\\IGN\\0001".to_string(), true);
        let mut names = HashMap::new();
        names.insert("DISPLAY\\OK\\0002".to_string(), "Desk".to_string());
        let payload = displays_payload(
            &displays,
            &ignored,
            &names,
            &HashMap::new(),
            Lang::En,
            VerboseStatus::default(),
        );
        let json = serde_json::to_value(&payload).expect("json");
        let text = json.to_string();
        assert_eq!(DEFAULT_URL, "http://127.0.0.1:8765/");
        assert_eq!(payload.title, "Huerig");
        assert!(!text.contains("Ignored panel"));
        assert!(!text.contains("3840"));
        assert!(!text.contains("Hz"));
        assert!(!text.contains("SDR"));
        assert_eq!(
            payload.items,
            vec![
                DisplayItem {
                    label: "Desk".to_string(),
                    value: "OK".to_string(),
                    level: Some("ok".to_string()),
                },
                DisplayItem {
                    label: "Yellow panel".to_string(),
                    value: "Warning".to_string(),
                    level: Some("warn".to_string()),
                },
                DisplayItem {
                    label: "profile is not loaded".to_string(),
                    value: String::new(),
                    level: None,
                },
                DisplayItem {
                    label: "Red panel".to_string(),
                    value: "Failed".to_string(),
                    level: Some("error".to_string()),
                },
                DisplayItem {
                    label: "Does not match profile!".to_string(),
                    value: String::new(),
                    level: None,
                },
            ]
        );
        assert_eq!(json["items"][0]["value"], "OK");
        assert!(json["items"][2].get("level").is_none());

        let verbose_green = displays_payload(
            &displays,
            &ignored,
            &names,
            &HashMap::new(),
            Lang::En,
            VerboseStatus {
                green: true,
                yellow: true,
                red: true,
            },
        );
        assert_eq!(
            verbose_green.items[1],
            DisplayItem {
                label: "Matches profile".to_string(),
                value: String::new(),
                level: None,
            }
        );
    }
}
