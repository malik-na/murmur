//! Cloud-provider API keys: Murmur's credentials file first, then environment variables.
//! Key values are never logged.

use crate::types::CloudProvider;
use anyhow::{anyhow, Result};
use std::sync::OnceLock;

fn account(p: CloudProvider) -> &'static str {
    match p {
        CloudProvider::Claude => "anthropic-api-key",
        CloudProvider::ChatGpt => "openai-api-key",
        CloudProvider::Grok => "xai-api-key",
    }
}

fn env_name(p: CloudProvider) -> &'static str {
    match p {
        CloudProvider::Claude => "ANTHROPIC_API_KEY",
        CloudProvider::ChatGpt => "OPENAI_API_KEY",
        CloudProvider::Grok => "XAI_API_KEY",
    }
}

pub fn console_url(p: CloudProvider) -> &'static str {
    match p {
        CloudProvider::Claude => "https://platform.claude.com/",
        CloudProvider::ChatGpt => "https://platform.openai.com/api-keys",
        CloudProvider::Grok => "https://console.x.ai",
    }
}

fn saved_key(p: CloudProvider) -> Option<String> {
    crate::secrets::get(account(p)).map(|k| k.trim().to_string()).filter(|k| !k.is_empty())
}

/// Environment lookup, cached for the process lifetime. Apps launched from Finder don't inherit
/// shell variables, so Claude's key is also read from launchd.
fn env_key(p: CloudProvider) -> Option<&'static str> {
    static CLAUDE: OnceLock<Option<String>> = OnceLock::new();
    static OPENAI: OnceLock<Option<String>> = OnceLock::new();
    static XAI: OnceLock<Option<String>> = OnceLock::new();
    let cell = match p {
        CloudProvider::Claude => &CLAUDE,
        CloudProvider::ChatGpt => &OPENAI,
        CloudProvider::Grok => &XAI,
    };
    cell.get_or_init(|| {
        let name = env_name(p);
        let from_env = std::env::var(name).ok().map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
        if p != CloudProvider::Claude {
            return from_env;
        }
        from_env.or_else(|| {
            let out = std::process::Command::new("launchctl").args(["getenv", name]).output().ok()?;
            Some(String::from_utf8(out.stdout).ok()?.trim().to_string()).filter(|k| !k.is_empty())
        })
    })
    .as_deref()
}

pub fn api_key(p: CloudProvider) -> Option<String> {
    saved_key(p).or_else(|| env_key(p).map(str::to_string))
}

/// Where `api_key` would read from, for the UI.
pub fn key_source(p: CloudProvider) -> Option<&'static str> {
    if saved_key(p).is_some() {
        Some("saved")
    } else if env_key(p).is_some() {
        Some("environment")
    } else {
        None
    }
}

pub fn set_api_key(p: CloudProvider, key: &str) -> Result<()> {
    let key = key.trim();
    if key.is_empty() {
        return Err(anyhow!("API key is empty"));
    }
    crate::secrets::set(account(p), key)
}

/// Removes the saved key; a missing entry is not an error.
pub fn delete_api_key(p: CloudProvider) -> Result<()> {
    crate::secrets::delete(account(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_urls() {
        assert_eq!(console_url(CloudProvider::Claude), "https://platform.claude.com/");
        assert_eq!(console_url(CloudProvider::ChatGpt), "https://platform.openai.com/api-keys");
        assert_eq!(console_url(CloudProvider::Grok), "https://console.x.ai");
    }

    #[test]
    fn accounts_are_distinct() {
        let a: std::collections::HashSet<_> = CloudProvider::ALL.iter().map(|p| account(*p)).collect();
        assert_eq!(a.len(), 3);
    }

    #[test]
    fn empty_key_rejected() {
        assert!(set_api_key(CloudProvider::Claude, "   ").is_err());
    }
}
