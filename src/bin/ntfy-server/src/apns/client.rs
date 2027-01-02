//! Talks to Apple.

use std::{
    fs,
    path::PathBuf,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use anyhow::{Context, anyhow};
use aws_lc_rs::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use reqwest::{StatusCode, blocking};
use rustls_pki_types::{PrivatePkcs8KeyDer, pem::PemObject};
use serde::Deserialize;
use serde_json::json;
use thiserror::Error;

use crate::{
    devices::{Device, Platform},
    event::now,
};

const TIMEOUT: Duration = Duration::from_secs(10);
/// Apple refuses tokens that are older than an hour, and also new ones within 20 minutes.
const TOKEN_LIFETIME: Duration = Duration::from_mins(45);

/// What Apple needs to know to accept notifications for an app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// File with the private key from the developer account.
    pub key_file: PathBuf,
    /// Name of that key.
    pub key_id: String,
    /// The developer account.
    pub team_id: String,
    /// The app.
    pub bundle_id: String,
}

/// One notification for one phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    /// Name on the phone, where a new notification replaces one with the same name.
    pub id: String,
    /// When Apple gives up on a phone that is off, in seconds since the Unix epoch.
    pub expires: i64,
    /// The content, as JSON.
    pub payload: String,
}

/// Why Apple did not take a notification.
#[derive(Debug, Error)]
pub enum SendError {
    /// The app is not on that phone anymore.
    #[error("the phone is gone: {0}")]
    Gone(String),
    /// Trying again may help.
    #[error("temporary failure: {0}")]
    Temporary(String),
    /// Trying again does not help.
    #[error("{0}")]
    Refused(String),
}

/// Something that sends notifications. In tests, this is not Apple.
///
/// A trait is like an abstract base class in Python.
pub trait Sender {
    /// Send a notification.
    ///
    /// # Arguments
    ///
    /// * `device` - The phone
    /// * `notification` - What to send
    ///
    /// # Errors
    ///
    /// Returns an error that says whether to try again.
    fn send(&self, device: &Device, notification: &Notification) -> Result<(), SendError>;
}

/// The answer to a notification that Apple refuses.
#[derive(Debug, Default, Deserialize)]
struct Refusal {
    #[serde(default)]
    reason: String,
}

/// Sends notifications to Apple.
pub struct Client {
    http: blocking::Client,
    key: EcdsaKeyPair,
    settings: Settings,
    /// Proves to Apple who we are, and when it was made.
    token: Mutex<Option<(String, Instant)>>,
}

/// Decide what a refusal by Apple means.
fn classify(status: StatusCode, reason: &str) -> SendError {
    let is_gone = status == StatusCode::GONE
        || matches!(reason, "Unregistered" | "BadDeviceToken" | "ExpiredToken");
    let text = format!("Apple responded with HTTP {} {reason}", status.as_u16());
    if is_gone {
        SendError::Gone(text)
    } else if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        SendError::Temporary(text)
    } else {
        SendError::Refused(text)
    }
}

/// Read the private key as it is downloaded from Apple.
fn read_key(pem: &[u8]) -> anyhow::Result<EcdsaKeyPair> {
    let key = PrivatePkcs8KeyDer::from_pem_slice(pem)
        .map_err(|error| anyhow!("this is not a .p8 file from Apple: {error}"))?;
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, key.secret_pkcs8_der())
        .map_err(|error| anyhow!("this is not a push key from Apple: {error}"))
}

/// Make the token that proves to Apple who we are, which is a JWT (RFC 7519).
fn sign_token(key: &EcdsaKeyPair, settings: &Settings, now: i64) -> Result<String, SendError> {
    let encode = |bytes: &[u8]| BASE64_URL_SAFE_NO_PAD.encode(bytes);
    let header = json!({"alg": "ES256", "kid": settings.key_id}).to_string();
    let claims = json!({"iss": settings.team_id, "iat": now}).to_string();
    let content = format!(
        "{}.{}",
        encode(header.as_bytes()),
        encode(claims.as_bytes())
    );
    let signature = key
        .sign(&SystemRandom::new(), content.as_bytes())
        .map_err(|error| SendError::Refused(format!("cannot sign: {error}")))?;
    Ok(format!("{content}.{}", encode(signature.as_ref())))
}

impl Client {
    /// Prepare to send. This does not contact Apple yet.
    ///
    /// # Arguments
    ///
    /// * `settings` - What Apple needs to know
    ///
    /// # Errors
    ///
    /// Returns an error if the key cannot be read.
    pub fn new(settings: Settings) -> anyhow::Result<Self> {
        let file = settings.key_file.display();
        let pem = fs::read(&settings.key_file).with_context(|| format!("cannot read {file}"))?;
        let key = read_key(&pem).with_context(|| format!("cannot use {file}"))?;
        Ok(Self {
            http: blocking::Client::builder().timeout(TIMEOUT).build()?,
            key,
            settings,
            token: Mutex::new(None),
        })
    }

    fn token(&self) -> Result<String, SendError> {
        let mut token = self.token.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((token, made)) = &*token
            && made.elapsed() < TOKEN_LIFETIME
        {
            return Ok(token.clone());
        }
        let (new, _) = token.insert((
            sign_token(&self.key, &self.settings, now())?,
            Instant::now(),
        ));
        Ok(new.clone())
    }

    fn post(&self, device: &Device, notification: &Notification) -> Result<(), SendError> {
        let server = match device.platform {
            Platform::Production => "https://api.push.apple.com",
            Platform::Sandbox => "https://api.sandbox.push.apple.com",
        };
        let response = self
            .http
            .post(format!("{server}/3/device/{}", device.token))
            .bearer_auth(self.token()?)
            .header("apns-topic", &self.settings.bundle_id)
            // Apple also has silent notifications, but iOS often holds them back for many minutes.
            .header("apns-push-type", "alert")
            .header("apns-priority", "10")
            .header("apns-expiration", notification.expires)
            .header("apns-collapse-id", &notification.id)
            .body(notification.payload.clone())
            .send()
            // The address has the token of the phone, which must not be in the log.
            .map_err(|error| SendError::Temporary(format!("{:#}", anyhow!(error.without_url()))))?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        // Without a reason, the status has to do.
        let refusal: Refusal = response
            .text()
            .ok()
            .and_then(|body| serde_json::from_str(&body).ok())
            .unwrap_or_default();
        if refusal.reason == "ExpiredProviderToken" {
            *self.token.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
        Err(classify(status, &refusal.reason))
    }
}

impl Sender for Client {
    fn send(&self, device: &Device, notification: &Notification) -> Result<(), SendError> {
        match self.post(device, notification) {
            // The clock may be wrong, or the computer was asleep. Once more, with a new token.
            Err(SendError::Refused(reason)) if reason.contains("ExpiredProviderToken") => {
                self.post(device, notification)
            }
            result => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED, KeyPair, UnparsedPublicKey};
    use base64::prelude::BASE64_STANDARD;
    use serde_json::Value;

    /// A new key, in the form of a file from Apple.
    fn key_file() -> String {
        let key = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap();
        let content = BASE64_STANDARD.encode(key.to_pkcs8v1().unwrap());
        format!("-----BEGIN PRIVATE KEY-----\n{content}\n-----END PRIVATE KEY-----")
    }

    #[test]
    fn tokens_are_signed() {
        let key = read_key(key_file().as_bytes()).unwrap();
        let settings = Settings {
            key_file: PathBuf::new(),
            key_id: "KEY".to_owned(),
            team_id: "TEAM".to_owned(),
            bundle_id: "app".to_owned(),
        };

        let token = sign_token(&key, &settings, 5).unwrap();

        let (content, signature) = token.rsplit_once('.').unwrap();
        let decode = |text: &str| BASE64_URL_SAFE_NO_PAD.decode(text).unwrap();
        let parts: Vec<Value> = content
            .split('.')
            .map(|part| serde_json::from_slice(&decode(part)).unwrap())
            .collect();
        assert_eq!(
            parts,
            [
                json!({"alg": "ES256", "kid": "KEY"}),
                json!({"iss": "TEAM", "iat": 5})
            ]
        );
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key.public_key())
            .verify(content.as_bytes(), &decode(signature))
            .unwrap();
    }

    #[test]
    fn other_files_are_not_keys() {
        for pem in [
            "",
            "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n",
        ] {
            assert!(read_key(pem.as_bytes()).is_err());
        }
    }

    #[test]
    fn refusals_say_whether_to_try_again() {
        let kind =
            |status, reason: &str| match classify(StatusCode::from_u16(status).unwrap(), reason) {
                SendError::Gone(_) => "gone",
                SendError::Temporary(_) => "temporary",
                SendError::Refused(_) => "refused",
            };

        assert_eq!(kind(410, "Unregistered"), "gone");
        assert_eq!(kind(400, "BadDeviceToken"), "gone");
        assert_eq!(kind(429, "TooManyRequests"), "temporary");
        assert_eq!(kind(503, ""), "temporary");
        assert_eq!(kind(403, "InvalidProviderToken"), "refused");
    }
}
