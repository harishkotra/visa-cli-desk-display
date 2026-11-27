mod backend;
mod display;
#[cfg(feature = "diy")]
mod voice;

use std::{
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{anyhow, ensure, Result};
use esp_idf_svc::{
    eventloop::EspSystemEventLoop,
    hal::{
        gpio::{PinDriver, Pull},
        prelude::Peripherals,
    },
    nvs::EspDefaultNvsPartition,
    wifi::{AuthMethod, ClientConfiguration, Configuration, EspWifi},
};
use log::{info, warn};

use backend::{Action, Backend, BridgeMode};
use display::{Display, Tone};

const WIFI_SSID: &str = match option_env!("VISACLI_WIFI_SSID") {
    Some(value) => value,
    None => "",
};
const WIFI_PASSWORD: &str = match option_env!("VISACLI_WIFI_PASSWORD") {
    Some(value) => value,
    None => "",
};
const BACKEND_URL: &str = match option_env!("VISACLI_BACKEND_URL") {
    Some(value) => value,
    None => "",
};
const DEVICE_TOKEN: &str = match option_env!("VISACLI_DEVICE_TOKEN") {
    Some(value) => value,
    None => "",
};
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const DEBOUNCE: Duration = Duration::from_millis(40);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RETRY_DELAY: Duration = Duration::from_secs(5);

fn main() -> Result<()> {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    info!("VisaCLI firmware starting ({})", display::PROFILE);

    let peripherals = Peripherals::take()?;
    let mut button = PinDriver::input(peripherals.pins.gpio0)?;
    button.set_pull(Pull::Up)?;
    let mut debounce = Button::new(button.is_low());
    #[cfg(not(feature = "diy"))]
    let lcd = Display::new(
        peripherals.pins.gpio41,
        peripherals.i2c0,
        peripherals.pins.gpio48,
        peripherals.pins.gpio45,
    );
    #[cfg(feature = "diy")]
    let lcd = Display::new(peripherals.spi3, peripherals.ledc, peripherals.pins.gpio42);
    let mut display = match lcd {
        Ok(display) => {
            info!("LCD initialized");
            Some(display)
        }
        Err(error) => {
            warn!("LCD unavailable: {error:#}");
            None
        }
    };

    #[cfg(feature = "diy")]
    let voice = voice::Voice::start(
        peripherals.i2s1,
        peripherals.pins.gpio15,
        peripherals.pins.gpio7,
        peripherals.pins.gpio16,
    )
    .unwrap_or_else(|error| {
        warn!("DIY speaker unavailable: {error:#}");
        None
    });

    let (wifi_config, backend) = match configuration() {
        Ok(config) => config,
        Err(error) => {
            show(
                &mut display,
                Tone::Error,
                "Setup required",
                &error.to_string(),
                "Set build variables",
            );
            loop {
                if debounce.poll(button.is_low(), Instant::now()) {
                    info!("K0 pressed (Wi-Fi setup required)");
                }
                sleep(POLL_INTERVAL);
            }
        }
    };

    let event_loop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;
    let mut wifi = EspWifi::new(peripherals.modem, event_loop, Some(nvs))?;
    wifi.set_configuration(&Configuration::Client(wifi_config))?;
    wifi.start()?;

    let mut connection = Connection::RetryAt(Instant::now());
    let mut next_action = Action::Status;
    let mut backend_ready = false;
    loop {
        let now = Instant::now();
        let pressed = debounce.poll(button.is_low(), now);
        let online = wifi.is_up().unwrap_or_else(|error| {
            warn!("Wi-Fi state: {error}");
            false
        });

        match connection {
            Connection::Online if !online => {
                backend_ready = false;
                connection = Connection::RetryAt(now + RETRY_DELAY);
                show(
                    &mut display,
                    Tone::Error,
                    "Wi-Fi disconnected",
                    "Retrying in 5 seconds.",
                    "",
                );
            }
            Connection::Online if pressed && backend_ready => {
                #[cfg(feature = "diy")]
                if let Some(voice) = &voice {
                    voice.prompt(Some(next_action));
                }
                show(
                    &mut display,
                    Tone::Working,
                    next_action.title(),
                    "Contacting VisaCLI...",
                    "",
                );
                match backend.call(next_action) {
                    Ok(result) => {
                        let title = next_action.title();
                        next_action = next_action.next();
                        show(
                            &mut display,
                            Tone::Ready,
                            title,
                            &result,
                            &format!("K0: {}", next_action.title()),
                        );
                    }
                    Err(error) => show_error(&mut display, "Request failed", &error),
                }
            }
            Connection::Online if pressed => {
                #[cfg(feature = "diy")]
                if let Some(voice) = &voice {
                    voice.prompt(None);
                }
                backend_ready = check_backend(&mut display, &backend, next_action);
            }
            _ if online && !matches!(connection, Connection::Online) => {
                connection = Connection::Online;
                if let Ok(ip_info) = wifi.sta_netif().get_ip_info() {
                    info!("DHCP address: {}", ip_info.ip);
                }
                backend_ready = check_backend(&mut display, &backend, next_action);
            }
            Connection::Connecting(deadline) if now >= deadline => {
                if let Err(error) = wifi.disconnect() {
                    warn!("Wi-Fi disconnect: {error}");
                }
                connection = Connection::RetryAt(now + RETRY_DELAY);
                show(
                    &mut display,
                    Tone::Error,
                    "Wi-Fi timed out",
                    "Check network and password. Retrying in 5 seconds.",
                    "",
                );
            }
            Connection::RetryAt(deadline) if now >= deadline => {
                show(
                    &mut display,
                    Tone::Working,
                    "Connecting to Wi-Fi",
                    "Waiting for a DHCP address...",
                    "",
                );
                match wifi.connect() {
                    Ok(()) => connection = Connection::Connecting(now + CONNECT_TIMEOUT),
                    Err(error) => {
                        warn!("Wi-Fi connect: {error}");
                        connection = Connection::RetryAt(now + RETRY_DELAY);
                        show(
                            &mut display,
                            Tone::Error,
                            "Wi-Fi unavailable",
                            "Retrying in 5 seconds.",
                            "",
                        );
                    }
                }
            }
            _ => {}
        }

        sleep(POLL_INTERVAL);
    }
}

enum Connection {
    Connecting(Instant),
    RetryAt(Instant),
    Online,
}

struct Button {
    sampled: bool,
    stable: bool,
    changed_at: Instant,
}

impl Button {
    fn new(pressed: bool) -> Self {
        Self {
            sampled: pressed,
            stable: pressed,
            changed_at: Instant::now(),
        }
    }

    fn poll(&mut self, pressed: bool, now: Instant) -> bool {
        if pressed != self.sampled {
            self.sampled = pressed;
            self.changed_at = now;
        }
        if self.sampled != self.stable && now.duration_since(self.changed_at) >= DEBOUNCE {
            self.stable = self.sampled;
            return self.stable;
        }
        false
    }
}

fn configuration() -> Result<(ClientConfiguration, Backend)> {
    ensure!(!WIFI_SSID.is_empty(), "Set VISACLI_WIFI_SSID.");
    let ssid = WIFI_SSID
        .try_into()
        .map_err(|_| anyhow!("Wi-Fi SSID must fit in 32 bytes."))?;
    let password = WIFI_PASSWORD
        .try_into()
        .map_err(|_| anyhow!("Wi-Fi password must fit in 64 bytes."))?;
    ensure!(
        WIFI_PASSWORD.is_empty() || WIFI_PASSWORD.len() >= 8,
        "Wi-Fi password needs at least 8 bytes."
    );
    ensure!(
        WIFI_PASSWORD.len() != 64 || WIFI_PASSWORD.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "A 64-byte Wi-Fi key must be hexadecimal."
    );
    ensure!(
        !WIFI_SSID.contains('\0') && !WIFI_PASSWORD.contains('\0'),
        "Wi-Fi configuration contains NUL."
    );
    ensure!(
        DEVICE_TOKEN.len() == 64
            && DEVICE_TOKEN
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "Set VISACLI_DEVICE_TOKEN."
    );
    let base = BACKEND_URL.trim_end_matches('/');
    let authority = base
        .strip_prefix("http://")
        .ok_or_else(|| anyhow!("Set VISACLI_BACKEND_URL to http://HOST:PORT."))?;
    ensure!(
        !authority.is_empty()
            && !authority.contains(['/', '?', '#', '@'])
            && !authority
                .chars()
                .any(|c| c.is_whitespace() || c.is_control()),
        "Set VISACLI_BACKEND_URL to http://HOST:PORT."
    );
    let auth_method = if WIFI_PASSWORD.is_empty() {
        AuthMethod::None
    } else {
        AuthMethod::WPA2Personal
    };
    Ok((
        ClientConfiguration {
            ssid,
            password,
            auth_method,
            ..Default::default()
        },
        Backend::new(base, DEVICE_TOKEN),
    ))
}

fn check_backend(display: &mut Option<Display>, backend: &Backend, next_action: Action) -> bool {
    show(
        display,
        Tone::Working,
        "Checking backend",
        "Requesting /health...",
        "",
    );
    match backend.health() {
        Ok(mode) => {
            let (title, detail) = match mode {
                BridgeMode::Live => ("VisaCLI online", "Connected to Visa CLI."),
                BridgeMode::Demo => ("VisaCLI demo", "Sample status and activity."),
            };
            show(
                display,
                Tone::Ready,
                title,
                detail,
                &format!("K0: {}", next_action.title()),
            );
            true
        }
        Err(error) => {
            show_error(display, "Backend unavailable", &error);
            false
        }
    }
}

fn show_error(display: &mut Option<Display>, title: &str, error: &anyhow::Error) {
    warn!("{title}: {error:#}");
    show(display, Tone::Error, title, &error.to_string(), "K0: Retry");
}

fn show(display: &mut Option<Display>, tone: Tone, title: &str, detail: &str, hint: &str) {
    info!("{title}: {detail}");
    if let Some(lcd) = display {
        if let Err(error) = lcd.show(tone, title, detail, hint) {
            warn!("LCD update failed: {error:#}");
            *display = None;
        }
    }
}
