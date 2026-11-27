use std::time::Duration;

use anyhow::{ensure, Context, Result};
use embedded_svc::http::{client::Client, Method};
use esp_idf_svc::http::client::{Configuration, EspHttpConnection, FollowRedirectsPolicy};
use serde_json::Value;

#[derive(Clone, Copy)]
pub enum Action {
    Status,
    Activity,
}

pub enum BridgeMode {
    Live,
    Demo,
}

impl Action {
    pub fn title(self) -> &'static str {
        match self {
            Self::Status => "Agent status",
            Self::Activity => "Recent activity",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Status => Self::Activity,
            Self::Activity => Self::Status,
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Status => "/status",
            Self::Activity => "/activity",
        }
    }
}

pub struct Backend {
    base_url: String,
    token: &'static str,
}

impl Backend {
    pub fn new(base_url: &str, token: &'static str) -> Self {
        Self {
            base_url: base_url.to_owned(),
            token,
        }
    }

    pub fn health(&self) -> Result<BridgeMode> {
        let health = self.get("/health")?;
        ensure!(
            health["ok"] == true && health["service"] == "visacli-device-bridge",
            "Expected the Visa CLI device bridge"
        );
        match health["mode"].as_str() {
            Some("live") => Ok(BridgeMode::Live),
            Some("demo") => Ok(BridgeMode::Demo),
            _ => anyhow::bail!("Invalid bridge mode"),
        }
    }

    pub fn call(&self, action: Action) -> Result<String> {
        self.get(action.path())?["text"]
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
            .context("Visa CLI returned no summary")
    }

    fn get(&self, path: &str) -> Result<Value> {
        let connection = EspHttpConnection::new(&Configuration {
            timeout: Some(Duration::from_secs(10)),
            follow_redirects_policy: FollowRedirectsPolicy::FollowNone,
            ..Default::default()
        })?;
        let mut http = Client::wrap(connection);
        let url = format!("{}{path}", self.base_url);
        let headers = [("X-Device-Token", self.token)];
        let mut response = http.request(Method::Get, &url, &headers)?.submit()?;
        let status = response.status();
        let mut buffer = [0; 1024];
        let mut used = 0;
        loop {
            ensure!(used < buffer.len(), "Bridge response too large");
            let count = response.read(&mut buffer[used..])?;
            if count == 0 {
                break;
            }
            used += count;
        }
        let result: Value =
            serde_json::from_slice(&buffer[..used]).context("Invalid bridge response")?;
        ensure!(
            (200..300).contains(&status),
            "{}",
            result["error"].as_str().unwrap_or("Bridge request failed")
        );
        Ok(result)
    }
}
