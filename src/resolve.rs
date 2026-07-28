//! Turning user input (URI / URL / bare id) into a resolved [`Target`].

use std::ops::{Deref, DerefMut};

use anyhow::{Result, anyhow, bail};
use librespot::core::{SpotifyUri, spotify_id::SpotifyId};

pub struct SpotifyUriType(SpotifyUri);

impl Deref for SpotifyUriType {
    type Target = SpotifyUri;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for SpotifyUriType {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl From<SpotifyUri> for SpotifyUriType {
    fn from(uri: SpotifyUri) -> Self {
        SpotifyUriType(uri)
    }
}

/// What the user's input refers to. A single item may be a track or a podcast/
/// audiobook episode; playlists and albums are collections of tracks, and a
/// show is a collection of episodes.
pub enum Target {
    Item(SpotifyUriType),
    Playlist(SpotifyUriType),
    Album(SpotifyUriType),
    Show(SpotifyUriType),
}

impl TryFrom<&str> for Target {
    type Error = anyhow::Error;

    /// Detect whether the input refers to a single item (track or episode), a
    /// playlist, an album, or a show, and build its URI.
    ///
    /// Accepts `spotify:` URIs (any form),
    /// `open.spotify.com/{track,episode,playlist,album,show}/<id>` URLs, and
    /// bare base-62 ids (assumed to be tracks).
    fn try_from(input: &str) -> Result<Self> {
        let input = input.trim();

        if input.starts_with("spotify:") {
            return match SpotifyUri::from_uri(input)
                .map_err(|e| anyhow!("invalid spotify uri: {e:?}"))?
            {
                uri @ (SpotifyUri::Track { .. } | SpotifyUri::Episode { .. }) => {
                    Ok(Target::Item(uri.into()))
                }
                uri @ SpotifyUri::Playlist { .. } => Ok(Target::Playlist(uri.into())),
                uri @ SpotifyUri::Album { .. } => Ok(Target::Album(uri.into())),
                uri @ SpotifyUri::Show { .. } => Ok(Target::Show(uri.into())),
                _ => bail!(
                    "unsupported spotify item type (expected a track, episode, playlist, album, or show)"
                ),
            };
        }

        // URL form: find the "/track/", "/episode/", "/playlist/", or "/album/<id>" segment.
        if input.contains('/') {
            let segments: Vec<&str> = input.split('/').collect();
            for w in segments.windows(2) {
                let id = w[1].split('?').next().unwrap_or(w[1]);
                match w[0] {
                    "track" => {
                        let id = SpotifyId::from_base62(id)
                            .map_err(|e| anyhow!("invalid track id '{id}': {e:?}"))?;
                        return Ok(Target::Item(SpotifyUri::Track { id }.into()));
                    }
                    "episode" => {
                        let id = SpotifyId::from_base62(id)
                            .map_err(|e| anyhow!("invalid episode id '{id}': {e:?}"))?;
                        return Ok(Target::Item(SpotifyUri::Episode { id }.into()));
                    }
                    "playlist" => {
                        let id = SpotifyId::from_base62(id)
                            .map_err(|e| anyhow!("invalid playlist id '{id}': {e:?}"))?;
                        return Ok(Target::Playlist(
                            SpotifyUri::Playlist { user: None, id }.into(),
                        ));
                    }
                    "album" => {
                        let id = SpotifyId::from_base62(id)
                            .map_err(|e| anyhow!("invalid album id '{id}': {e:?}"))?;
                        return Ok(Target::Album(SpotifyUri::Album { id }.into()));
                    }
                    "show" => {
                        let id = SpotifyId::from_base62(id)
                            .map_err(|e| anyhow!("invalid show id '{id}': {e:?}"))?;
                        return Ok(Target::Show(SpotifyUri::Show { id }.into()));
                    }
                    _ => {}
                }
            }
            bail!("could not find a track, episode, playlist, album, or show id in '{input}'");
        }

        // Bare id: assume a track.
        let id = input.split('?').next().unwrap_or(input);
        let id = SpotifyId::from_base62(id)
            .map_err(|e| anyhow!("not a valid Spotify id '{id}': {e:?}"))?;
        Ok(Target::Item(SpotifyUri::Track { id }.into()))
    }
}

impl SpotifyUriType {
    /// The base-62 id of a URI, used as a filename fallback.
    pub fn id(&self) -> String {
        match self.0 {
            SpotifyUri::Track { id }
            | SpotifyUri::Episode { id }
            | SpotifyUri::Album { id }
            | SpotifyUri::Playlist { id, .. } => {
                id.to_base62().unwrap_or_else(|_| "unknown".to_string())
            }
            _ => "unknown".to_string(),
        }
    }

    /// Human label for a single-item URI, used in the match line.
    pub fn item_kind(&self) -> &'static str {
        match self.0 {
            SpotifyUri::Episode { .. } => "Episode",
            _ => "Track",
        }
    }
}
