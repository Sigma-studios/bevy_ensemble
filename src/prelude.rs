//! Convenience re-exports for common `bevy_ensemble` usage.
//!
//! ```rust,ignore
//! use bevy_ensemble::prelude::*;
//! ```
//!
//! This includes everything most game code needs: the plugin, components for
//! querying lobbies and participants, message types for sending and receiving,
//! the registration trait, and core identity types.

pub use crate::{
    // Broadcast
    BroadcastLobbyMessage,
    // Messages & events
    EnsembleAppExt,
    // Plugin
    EnsemblePlugin,
    // Transport
    EnsembleTransportAppExt,
    // Lobby components
    Host,
    // Values the host owns
    HostOwnedPlugin,
    // Session requests
    JoinLobby,
    LeaveLobby,
    Lobby,
    LobbyBroadcastAppExt,

    LobbyBroadcastPlugin,

    LobbyClient,
    LobbyJoinFailed,
    LobbyMessage,
    LobbyMetadata,
    // Participant components
    LobbyParticipant,
    LobbyParticipantOf,
    LobbyParticipants,
    LobbyVisibility,

    // Identity
    LocalMultiplayerPlayerId,
    // Player data
    LocalPlayerData,
    // Ping
    ParticipantLink,
    PeerRoute,
    PeerRtt,
    PeerRttJitter,
    PeerSilence,
    PeerWireRtt,

    PendingLobby,

    PersistedPlayerDataPlugin,
    PlayerData,
    PlayerDataPlugin,
    // Ownership
    PlayerOwned,
    PlayerOwnedEntities,

    PlayerUUID,

    // Lobby discovery
    PublicLobbies,
    PublicLobbyInfo,

    ReceivedEnsembleMessage,
    RefreshLobbies,
    // Relay with a filter
    RelayAppExt,
    RelayLimit,
    RelayMessage,
    Relaying,
    SendMode,
    // Large transfers
    SendTransfer,
    SetLobbyVisibility,
    SetPlayerData,

    StartHosting,

    TransferFailed,
    TransferPlugin,
    TransferReceived,
    TransferSent,
    Transfers,

    TransportBackend,
};

// The old name of `PeerSilence`, kept so games that read it still build.
#[allow(deprecated)]
pub use crate::PeerLastPong;

// Keeping a resource across sessions (feature `persistence`).
#[cfg(feature = "persistence")]
pub use crate::{PersistedResourcePlugin, Storage};

// Network metrics (feature `netmetrics`).
#[cfg(feature = "netmetrics")]
pub use crate::{NetMetrics, NetMetricsPlugin, NetSummaryPlugin};

// Diagnostics panel + network condition simulator (feature `netdebug`). Its styling and extension
// types are in `bevy_ensemble::diagnostics`.
#[cfg(feature = "netdebug")]
pub use crate::{
    ChannelModel, NetDebugConfig, NetDebugExtras, NetDebugPlugin, NetPreset, NetSim, NetSimClock,
    NetSimConfig, NetSimPlugin,
};
