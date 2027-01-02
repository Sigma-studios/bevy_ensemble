//! What a hosted lobby says about itself in the public list: its map, its mode, whether the match
//! has started. See [`LobbyMetadata`].

use std::collections::BTreeMap;

use bevy::prelude::*;

/// A few short `key → value` texts shown with a lobby in [`PublicLobbies`](crate::PublicLobbies).
///
/// As a resource, what this peer says about the lobby it hosts, whichever that is. Set it whenever
/// it changes, before or after hosting, and the backend carries it to the platform: the signalling
/// server on WebRTC, the lobby data on Steam. On a peer that hosts nothing it says nothing, and one
/// promoted to host says its own in place of the old host's.
///
/// ```rust,ignore
/// fn say_the_map(map: Res<CurrentMap>, mut metadata: ResMut<LobbyMetadata>) {
///     metadata.set("map", &map.name);
/// }
///
/// fn show(lobbies: Res<PublicLobbies>) {
///     for lobby in &lobbies.0 {
///         println!("{}: {}", lobby.host_name, lobby.metadata.get("map").unwrap_or("?"));
///     }
/// }
/// ```
///
/// At most [`MAX_ENTRIES`](Self::MAX_ENTRIES) entries and [`MAX_BYTES`](Self::MAX_BYTES) of keys
/// and values together: a list carries this for every lobby in it. It is the host's word about its
/// own lobby, like the host's name; check what is read before acting on it.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct LobbyMetadata(BTreeMap<String, String>);

impl LobbyMetadata {
    pub const MAX_ENTRIES: usize = 16;
    pub const MAX_BYTES: usize = 1024;

    /// Say `value` under `key`; an empty value takes the key away. `false`, with a warning and
    /// nothing changed, when it does not fit.
    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) -> bool {
        let (key, value) = (key.into(), value.into());
        if value.is_empty() {
            self.0.remove(&key);
            return true;
        }
        let others = self.0.iter().filter(|(other, _)| **other != key);
        let (entries, bytes) = others.fold((1, key.len() + value.len()), |(n, bytes), (k, v)| {
            (n + 1, bytes + k.len() + v.len())
        });
        if entries > Self::MAX_ENTRIES || bytes > Self::MAX_BYTES {
            warn!("no room for `{key}` in the lobby's metadata");
            return false;
        }
        self.0.insert(key, value);
        true
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    /// Every entry, by key.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// For a backend reading what a platform gives it. What does not fit is left out.
impl<K: Into<String>, V: Into<String>> FromIterator<(K, V)> for LobbyMetadata {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(entries: I) -> Self {
        let mut metadata = Self::default();
        for (key, value) in entries {
            metadata.set(key, value);
        }
        metadata
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_holds_what_fits_and_an_empty_value_is_none() {
        let mut metadata = LobbyMetadata::default();
        assert!(metadata.set("map", "arena"));
        assert!(metadata.set("map", "a".repeat(LobbyMetadata::MAX_BYTES - 3)));
        assert!(!metadata.set("mode", "x"), "over the bytes");
        assert!(
            metadata.set("map", "arena"),
            "a value is replaced, not added"
        );
        assert_eq!(metadata.get("map"), Some("arena"));
        assert!(metadata.set("map", ""));
        assert!(metadata.is_empty());

        let many: LobbyMetadata = (0..40).map(|i| (format!("{i:02}"), "x")).collect();
        assert_eq!(many.iter().count(), LobbyMetadata::MAX_ENTRIES);
    }
}
