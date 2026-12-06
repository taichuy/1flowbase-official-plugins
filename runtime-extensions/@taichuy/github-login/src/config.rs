use crate::{Failure, Result};
use serde::Deserialize;
use url::Url;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub public_origin: String,
    pub client_id: String,
    pub client_secret: String,
    // Applied by the host at exchange time, after checking existing bindings.
    #[allow(dead_code)]
    #[serde(default)]
    pub self_registration_enabled: bool,
    #[serde(default)]
    pub minimum_account_age_years: u32,
}
impl Config {
    fn origin(&self) -> Result<String> {
        let invalid = Failure("github_config_invalid");
        let url = Url::parse(&self.public_origin).map_err(|_| invalid)?;
        let (scheme, authority) = self.public_origin.split_once("://").ok_or(invalid)?;
        let authority = authority.strip_suffix('/').unwrap_or(authority);
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if !scheme.eq_ignore_ascii_case(url.scheme())
            || authority.contains(['/', '\\', '@', '?', '#'])
            || url.host_str().is_none()
            || !(url.scheme() == "https" || url.scheme() == "http" && local)
        {
            return Err(invalid);
        }
        Ok(url.origin().ascii_serialization())
    }
    pub fn validate(&self) -> Result<()> {
        if self.client_id.trim().is_empty() || self.client_secret.trim().is_empty() {
            return Err(Failure("github_config_invalid"));
        }
        self.origin().map(|_| ())
    }
    pub fn callback_url(&self, login_entry_id: &str) -> Result<String> {
        if login_entry_id.is_empty()
            || !login_entry_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(Failure("github_request_invalid"));
        }
        Ok(format!(
            "{}/api/public/auth/entries/{login_entry_id}/callback",
            self.origin()?
        ))
    }
}
