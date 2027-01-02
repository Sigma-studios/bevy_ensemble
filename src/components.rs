use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::PlayerUUID;

/// The local player's network identity.
///
/// Inserted as a resource when the local player creates or joins a lobby.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalMultiplayerPlayerId(pub PlayerUUID);

/// Marks an entity as an active, fully connected lobby.
///
/// Added by the platform backend once the lobby has been successfully created (for hosts)
/// or fully joined and handshaked (for clients). Before this component is present, the
/// entity will have [`PendingLobby`] instead.
///
/// # Querying
///
/// ```rust,ignore
/// // All active lobbies
/// fn system(lobbies: Query<Entity, With<Lobby>>) { .. }
///
/// // The lobby I'm hosting
/// fn host_system(lobby: Query<Entity, (With<Lobby>, With<Host>)>) { .. }
///
/// // The lobby I've joined as a client
/// fn client_system(lobby: Query<Entity, (With<Lobby>, Without<Host>)>) { .. }
/// ```
///
/// # Session state lives here
///
/// What only means something inside one session — packets held for a peer whose protocol has
/// not been compared, handshakes that matched before there was a seat to mark — is kept in
/// components on this entity (required by both `Lobby` and [`PendingLobby`], so it is there from
/// the first moment of a join). Despawning the lobby is then the whole reset: however a session
/// ends, nothing it collected can leak into the next one.
#[derive(Component)]
#[require(crate::registry::HeldUntilVerified, crate::handshake::ProtocolMatched)]
pub struct Lobby;

/// Marks a lobby entity that is waiting for the platform backend to finish setup.
///
/// Present from the moment a lobby creation or join is initiated until the backend
/// promotes it to [`Lobby`]. For hosts this happens when the platform confirms creation;
/// for clients it happens after the handshake with the host completes.
///
/// Automatically removed when [`Lobby`] is added.
///
/// Carries the same session state as [`Lobby`] does (see there): a join that dies while still
/// pending takes it with it.
#[derive(Component)]
#[require(crate::registry::HeldUntilVerified, crate::handshake::ProtocolMatched)]
pub struct PendingLobby;

/// Marks a lobby entity that has been requested for creation by the local player.
///
/// Spawned alongside [`PendingLobby`] and [`Host`] when a
/// [`StartHosting`](struct@crate::StartHosting) message is processed. The platform backend
/// observes entities with this component to initiate the actual lobby creation on the network.
///
/// Removed by the platform backend once the lobby is created.
#[derive(Component)]
pub struct RequestLobby;

/// Marks a lobby entity as being hosted by the local player.
///
/// The host is the authoritative source of truth for participant lists and is
/// responsible for relaying messages between clients. When a
/// [`LobbyMessage`](crate::LobbyMessage) is triggered on a host lobby, it is
/// automatically forwarded to all connected [`LobbyClient`] entities.
#[derive(Component)]
pub struct Host;

/// Marks an entity as a remote client connected to a hosted lobby.
///
/// Each `LobbyClient` entity represents a single remote player's connection.
/// These entities are children of the lobby (via [`LobbyParticipantOf`]) and carry
/// platform-specific connection data (e.g. `LobbyClientSteamId` in the Steam backend).
///
/// `LobbyClient` entities also carry a [`LobbyClientPlayerUuid`] component that maps
/// the connection to a [`PlayerUUID`].
#[derive(Component)]
pub struct LobbyClient;

/// Maps a [`LobbyClient`] entity to its [`PlayerUUID`].
///
/// Attached by the platform backend when a remote client connects. This is the bridge
/// between platform-specific connection identifiers and the platform-agnostic player
/// identity used by the rest of the system.
///
/// # For backend implementors
///
/// You must attach this component to every `LobbyClient` (or pending client) entity
/// so that the core systems can create [`LobbyParticipant`] records.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct LobbyClientPlayerUuid(pub PlayerUUID);

/// Data about a participant in a lobby.
///
/// Each player in a lobby (including the host) gets a `LobbyParticipant` entity
/// that is related to the lobby via [`LobbyParticipantOf`]. This component holds
/// the player's identity and role.
///
/// Participants are automatically synced across the network: the host broadcasts
/// changes via [`SyncLobbyParticipant`](crate::SyncLobbyParticipant), and clients
/// apply them locally.
///
/// # Querying
///
/// ```rust,ignore
/// // All participants in a specific lobby
/// fn show_roster(
///     lobby: Single<&LobbyParticipants, With<Lobby>>,
///     participants: Query<&LobbyParticipant>,
/// ) {
///     for &entity in lobby.iter() {
///         if let Ok(participant) = participants.get(entity) {
///             println!("Player {} (host: {})", participant.player_uuid, participant.is_host);
///         }
///     }
/// }
/// ```
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LobbyParticipant {
    pub player_uuid: PlayerUUID,
    pub is_host: bool,
}

/// Relationship linking a participant (or client) entity to its owning lobby.
///
/// Used on both [`LobbyParticipant`] entities and [`LobbyClient`] entities to
/// indicate which lobby they belong to. The inverse is [`LobbyParticipants`].
#[derive(Component)]
#[relationship(relationship_target = LobbyParticipants)]
pub struct LobbyParticipantOf(pub Entity);

/// Collects all entities related to a lobby via [`LobbyParticipantOf`].
///
/// Automatically maintained by Bevy's relationship system. Query this on a lobby
/// entity to get all participant and client entities.
#[derive(Component, Default)]
#[relationship_target(relationship = LobbyParticipantOf, linked_spawn)]
pub struct LobbyParticipants(Vec<Entity>);

impl LobbyParticipants {
    /// Returns a slice of all participant entities in this lobby.
    pub fn iter(&self) -> impl Iterator<Item = &Entity> {
        self.0.iter()
    }
}

/// How many players a lobby this peer hosts is made for — the one setting every backend reads.
///
/// [`EnsemblePlugin`](crate::EnsemblePlugin) starts it at 8; a game sets its own with
/// `app.insert_resource(MaxLobbyPlayers(n))`, before or after the plugin. Read when a lobby is
/// created, so a change applies to the next lobby hosted, not to one already running.
///
/// The platform enforces it and may cap it: the WebRTC signalling server at 64
/// (`server::MAX_PLAYERS`), Steam at 250 (`bevy_ensemble_steam::STEAM_MAX_LOBBY_MEMBERS`). `0` asks
/// for as many as the platform allows.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaxLobbyPlayers(pub u32);

impl Default for MaxLobbyPlayers {
    fn default() -> Self {
        Self(8)
    }
}

/// Summary information about a publicly listed lobby.
///
/// Used by backends that support lobby discovery (e.g. WebRTC signaling server).
/// The [`PublicLobbies`] resource contains a list of these.
#[derive(Clone, Debug, Default)]
pub struct PublicLobbyInfo {
    /// Backend-specific lobby identifier (e.g. server-assigned u64 for WebRTC).
    pub lobby_id: u64,
    /// Short join code for the lobby (e.g. "ABCD").
    pub code: String,
    /// Display name of the lobby host.
    pub host_name: String,
    /// Current number of players in the lobby.
    pub player_count: u32,
    /// Maximum number of players allowed.
    pub max_players: u32,
    /// What its host says about it: empty for a host, or a platform, that says nothing.
    pub metadata: crate::LobbyMetadata,
}

/// Whether a lobby is listed for anybody to find, or reachable only by its code.
///
/// On the lobby entity of the host from the moment [`StartHosting`](struct@crate::StartHosting)
/// spawns it, holding what the host asked for: write
/// [`SetLobbyVisibility`](crate::SetLobbyVisibility) to change it, and the backend carries the
/// change to the platform. A backend that finds the platform cannot do what was asked puts back
/// what the lobby actually is — a WebRTC signalling server older than lobby visibility lists every
/// lobby, so a host on one is put back to `Public` with a warning.
///
/// On a client it is what the platform last said about the lobby, where the platform says: the
/// WebRTC backend inserts it from the signalling server; the Steam backend does not, so a Steam
/// client has none.
///
/// Private is not secret. The code is four letters and anybody holding it can join; what changes
/// is only that nobody stumbles on the lobby in a listing.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LobbyVisibility {
    /// Listed: shows up in [`PublicLobbies`] for every peer of the same game.
    #[default]
    Public,
    /// Not listed: joined only through its code, or a link carrying it.
    Private,
}

impl LobbyVisibility {
    /// Whether a lobby of this visibility appears in listings.
    pub const fn is_listed(self) -> bool {
        matches!(self, Self::Public)
    }

    /// The visibility of a lobby that is, or is not, listed.
    pub const fn from_listed(listed: bool) -> Self {
        if listed { Self::Public } else { Self::Private }
    }
}

/// Resource containing the list of publicly available lobbies.
///
/// Populated by backends that support lobby discovery: for WebRTC from the signalling server's
/// lobby list, for Steam from a worldwide Steam lobby search of the game's public lobbies, friends'
/// first (`bevy_ensemble_steam::SteamLobbies`).
#[derive(Resource, Clone, Debug, Default)]
pub struct PublicLobbies(pub Vec<PublicLobbyInfo>);

/// Relationship marking an entity as owned by a specific player.
///
/// Use this to associate game entities (characters, inventories, etc.) with the
/// player who controls them. The inverse is [`PlayerOwnedEntities`].
#[derive(Component)]
#[relationship(relationship_target = PlayerOwnedEntities)]
pub struct PlayerOwned(pub Entity);

/// Collects all entities owned by a player via [`PlayerOwned`].
///
/// Automatically maintained by Bevy's relationship system.
#[derive(Component, Default)]
#[relationship_target(relationship = PlayerOwned, linked_spawn)]
pub struct PlayerOwnedEntities(Vec<Entity>);

/// Who the host of this peer's session is.
///
/// On the host, its own [`LocalMultiplayerPlayerId`]; on a client, the identity of the peer it
/// joined, set by the backend as part of joining — from the signalling server's answer, from the
/// Steam lobby's owner — before any data channel carries traffic. Removed with the lobby.
///
/// This is the one fact the trust boundary rests on: a [`MessageAuthority::HostOnly`] message is
/// accepted on a client only from this peer, whatever any packet claims about itself.
///
/// [`MessageAuthority::HostOnly`]: crate::MessageAuthority::HostOnly
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostUuid(pub PlayerUUID);
