//! Librespot session authentication (OAuth, cached credentials).

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use librespot::core::{
    authentication::Credentials, cache::Cache, config::SessionConfig, session::Session,
};
use librespot_oauth::OAuthClientBuilder;

/// Loopback port for the OAuth redirect. Spotify allows any 127.0.0.1 port.
const OAUTH_PORT: u16 = 5588;
/// We only need to stream audio; keep the scope minimal.
const OAUTH_SCOPES: &[&str] = &["streaming"];

/// Authenticate a librespot [`Session`], reusing cached credentials or running
/// the OAuth flow (opens a browser) on first use.
pub async fn connect_session() -> Result<Session> {
    let session_config = SessionConfig::default();

    let cache_dir = cache_dir()?;
    let cache = Cache::new(Some(cache_dir.as_path()), None, None, None)
        .context("opening credential cache")?;

    let credentials = match cache.credentials() {
        Some(creds) => {
            log::info!("using cached Spotify credentials");
            creds
        }
        None => {
            log::info!("no cached credentials — starting OAuth login in your browser");
            let token = OAuthClientBuilder::new(
                &session_config.client_id,
                &format!("http://127.0.0.1:{OAUTH_PORT}/login"),
                OAUTH_SCOPES.to_vec(),
            )
            .open_in_browser()
            .build()
            .map_err(|e| anyhow!("building OAuth client: {e}"))?
            .get_access_token_async()
            .await
            .map_err(|e| anyhow!("OAuth login failed: {e}"))?;
            Credentials::with_access_token(token.access_token)
        }
    };

    let session = Session::new(session_config, Some(cache));
    // `true` => store reusable credentials in the cache for next time.
    session
        .connect(credentials, true)
        .await
        .map_err(|e| anyhow!("session connect: {e}"))?;
    log::info!("logged in as {:?}", session.username());
    Ok(session)
}

fn cache_dir() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .context("cannot determine cache directory (set HOME or XDG_CACHE_HOME)")?;
    let dir = base.join("downspot");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}
