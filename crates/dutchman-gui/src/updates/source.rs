use super::{cache::Cache, model::Offer};
use crate::i18n::Text;
use std::sync::{Arc, Mutex};
pub trait Clock: Send + Sync {
    fn now(&self) -> u64;
}
pub struct SystemClock;
impl Clock for SystemClock {
    fn now(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }
}
pub enum Response {
    Body {
        bytes: Vec<u8>,
        etag: Option<String>,
    },
    Unchanged,
}
pub trait Transport: Send + Sync {
    fn get(&self, endpoint: &str, etag: Option<&str>) -> Result<Response, String>;
}
pub struct Http;
impl Transport for Http {
    fn get(&self, endpoint: &str, etag: Option<&str>) -> Result<Response, String> {
        crate::update::fetch(endpoint, etag).map(|r| match r {
            crate::update::Response::Body { bytes, etag } => Response::Body { bytes, etag },
            crate::update::Response::Unchanged => Response::Unchanged,
        })
    }
}
#[derive(Clone)]
pub struct Context {
    pub clock: Arc<dyn Clock>,
    /// Set by the scheduler; None for independent headless source checks.
    pub generation: Option<u64>,
    pub transport: Arc<dyn Transport>,
    pub cache: Arc<Mutex<Cache>>,
}
impl Context {
    pub fn fetch(
        &self,
        source: &str,
        endpoint: &str,
        validate: impl Fn(&[u8]) -> Result<(), String>,
    ) -> Result<Vec<u8>, String> {
        let old = {
            let cache = self
                .cache
                .lock()
                .map_err(|_| super::say(Text::UpdatesCacheBusy, &[]))?;
            if self.generation.is_some_and(|g| g != cache.generation) {
                return Err(super::say(Text::UpdatesCheckSuperseded, &[]));
            }
            cache.get(source, endpoint).cloned()
        };
        let old = old.filter(|entry| validate(&entry.body).is_ok());
        let response = self.transport.get(
            endpoint,
            old.as_ref()
                .and_then(|e| e.etag.as_deref())
                .filter(|tag| tag.len() <= 1024 && !tag.bytes().any(|b| b.is_ascii_control())),
        )?;
        let response = match response {
            Response::Unchanged if old.is_none() => self.transport.get(endpoint, None)?,
            r => r,
        };
        let (bytes, etag) = match response {
            Response::Body { bytes, etag } => (bytes, etag),
            Response::Unchanged => {
                let entry = old.ok_or_else(|| super::say(Text::UpdatesNoCachedUpdate, &[]))?;
                (entry.body, entry.etag)
            }
        };
        if bytes.len() > 1_048_576 {
            return Err(super::say(Text::UpdatesResponseTooLarge, &[]));
        }
        validate(&bytes)?;
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| super::say(Text::UpdatesCacheBusy, &[]))?;
        if self.generation.is_some_and(|g| g != cache.generation) {
            return Err(super::say(Text::UpdatesCheckSuperseded, &[]));
        }
        cache.put(source, endpoint, bytes.clone(), etag, self.clock.now());
        Ok(bytes)
    }
}
#[derive(Clone, Debug)]
pub enum Checked {
    Electronics {
        installed: crate::module_update::Installed,
        offer: Option<Offer>,
    },
    Offer(Offer),
    Silent(Vec<u8>),
    Current,
    CurrentVersion(String),
}
pub trait Source: Send + Sync {
    fn id(&self) -> &'static str;
    fn applicable(&self) -> bool {
        true
    }
    fn cadence(&self) -> u64 {
        3600
    }
    fn check(&self, context: &Context) -> Result<Checked, String>;
}
