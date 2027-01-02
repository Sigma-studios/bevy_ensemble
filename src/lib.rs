//! # bevy_ensemble
//!
//! An ECS-native networking abstraction for [Bevy](https://bevyengine.org/).
//!
//! `bevy_ensemble` provides a lobby-based multiplayer framework where all networking
//! state is expressed as Bevy components, relationships, and messages. Platform-specific
//! networking (Steam, Epic, raw sockets, etc.) is handled by separate backend crates
//! that implement the transport layer.
//!
//! # Architecture
//!
//! ```text
//! ┌─────────────────────────────────┐
//! │         Your Game Code          │
//! │  (reads components, sends msgs) │
//! └──────────────┬──────────────────┘
//!                │
//! ┌──────────────▼──────────────────┐
//! │        bevy_ensemble            │
//! │  (lobby lifecycle, participant  │
//! │   sync, message serialization)  │
//! └──────────────┬──────────────────┘
//!                │
//! ┌──────────────▼──────────────────┐
//! │     Platform Backend Crate      │
//! │  (e.g. bevy_ensemble_steam)     │
//! │  (network I/O, handshakes)      │
//! └─────────────────────────────────┘
//! ```
//!
//! # Quick Start
//!
//! ```rust,ignore
//! use bevy::prelude::*;
//! use bevy_ensemble::prelude::*;
//!
//! // 1. Define a custom message
//! #[derive(Message, Clone, Debug, serde::Serialize, serde::Deserialize)]
//! struct ChatMessage {
//!     text: String,
//! }
//!
//! // 2. Register it during app setup
//! fn main() {
//!     App::new()
//!         .add_plugins((DefaultPlugins, EnsemblePlugin))
//!         // Add your platform backend plugin here
//!         .register_ensemble_message_type::<ChatMessage>()
//!         .add_systems(Update, (send_chat, receive_chat))
//!         .run();
//! }
//!
//! // 3. Send messages by triggering LobbyMessage on a lobby entity
//! fn send_chat(mut commands: Commands, lobby: Single<Entity, With<Lobby>>) {
//!     commands.entity(*lobby).trigger(|entity| LobbyMessage {
//!         entity,
//!         message: ChatMessage { text: "Hello!".into() },
//!     });
//! }
//!
//! // 4. Receive messages via MessageReader
//! fn receive_chat(mut messages: MessageReader<ReceivedEnsembleMessage<ChatMessage>>) {
//!     for msg in messages.read() {
//!         println!("From {:?}: {}", msg.sender, msg.message.text);
//!     }
//! }
//! ```
//!
//! # Guides
//!
//! For detailed usage guides, see the `docs/` directory:
//! - [Lobbies](https://github.com/Sigma-studios/bevy_ensemble/blob/master/docs/lobbies.md) — creating, joining, and leaving lobbies
//! - [Participants](https://github.com/Sigma-studios/bevy_ensemble/blob/master/docs/participants.md) — player roster and ownership
//! - [Messaging](https://github.com/Sigma-studios/bevy_ensemble/blob/master/docs/messaging.md) — sending and receiving custom messages
//! - [Diagnostics](https://github.com/Sigma-studios/bevy_ensemble/blob/master/docs/diagnostics.md) — the F3 panel: styling it, adding to it
//! - [Writing a Backend](https://github.com/Sigma-studios/bevy_ensemble/blob/master/docs/backends.md) — implementing a platform backend
//!
//! # Testing a session
//!
//! `bevy_ensemble_loopback` is an in-process backend: N apps in one process on a clock you
//! control, over a link whose latency, jitter and loss are parameters. It is a real backend
//! rather than a mock — messages are encoded, routed by entity and decoded through the registry
//! exactly as they are on a socket — so netcode can have ordinary automated tests instead of two
//! windows and a stopwatch.

use bevy::prelude::*;

mod broadcast;
mod cadence;
mod components;
#[cfg(feature = "netdebug")]
pub mod diagnostics;
pub mod handshake;
mod host_owned;
mod link_report;
mod messages;
mod metadata;
mod migration;
#[cfg(feature = "netdebug")]
mod netdebug;
#[cfg(feature = "netmetrics")]
mod netmetrics;
#[cfg(feature = "netdebug")]
pub mod netsim;
#[cfg(feature = "netmetrics")]
mod netsummary;
pub(crate) mod observers;
pub mod outbound;
#[cfg(feature = "persistence")]
pub mod persistence;
mod ping;
mod player_data;
pub mod prelude;
pub mod registry;
mod relay;
mod route;
mod session;
mod systems;
mod transfer;
mod transport;
mod types;

pub use broadcast::{
    BroadcastLobbyMessage, LobbyBroadcastAppExt, LobbyBroadcastEnvelope, LobbyBroadcastPlugin,
};
pub use cadence::Cadence;
pub use components::*;
pub use handshake::{HandshakeVerified, ProtocolHandshake};
pub use host_owned::HostOwnedPlugin;
pub use link_report::{LinkEntry, ParticipantLink, ParticipantLinks};
pub use messages::*;
pub use metadata::LobbyMetadata;
pub use migration::{
    AwaitingHost, AwaitingSeat, HeldSeat, HostChanged, HostLossCause, HostLost, HostMigratable,
    HostMigrationTimeouts, LobbyClosed, NewHostNamed, ParticipantDeparted, Reconnectable,
    SeatLinkLost, VerifiedHost,
};
#[cfg(feature = "netdebug")]
pub use netdebug::{NetDebugConfig, NetDebugExtras, NetDebugPlugin};
#[cfg(feature = "netmetrics")]
pub use netmetrics::{NetMetrics, NetMetricsPlugin};
#[cfg(feature = "netdebug")]
pub use netsim::{ChannelModel, NetPreset, NetSim, NetSimClock, NetSimConfig, NetSimPlugin};
#[cfg(feature = "netmetrics")]
pub use netsummary::{NetSummary, NetSummaryPlugin};
pub use outbound::{MAX_DATAGRAM_BYTES, OutboundBatches, UNRELIABLE_ADVISORY_BYTES};
#[cfg(feature = "persistence")]
pub use persistence::{PersistedResourcePlugin, Storage};
#[allow(deprecated)]
pub use ping::PeerLastPong;
pub use ping::{
    EnsemblePing, EnsemblePong, HeardFrom, LivenessGrace, PeerReliableRtt, PeerRtt, PeerRttJitter,
    PeerSilence, PeerTimeout, PeerWireRtt, SeatRemoval,
};
pub use player_data::{
    LocalPlayerData, PersistedPlayerDataPlugin, PlayerData, PlayerDataPlugin, SetPlayerData,
    SyncPlayerData,
};
pub use registry::{
    EnsembleMessageRegistry, HANDSHAKE_INDEX, HeldUntilVerified, PROTOCOL_VERSION, RefusedPackets,
    TRANSPORT_KEEPALIVE_INDICES, decode_ensemble_packet, encode_ensemble_message, frame_packets,
    packet_index, unframe_packet,
};
pub use relay::{RelayAppExt, RelayLimit, RelayMessage, Relaying};
pub use route::PeerRoute;
pub use session::{
    CloseLobby, JoinLobby, LeaveLobby, LobbyJoinFailed, LobbyLeft, LobbyLeftReason, RefreshLobbies,
    SetLobbyVisibility,
};
pub use transfer::{
    SendTransfer, TransferFailed, TransferFailure, TransferPlugin, TransferProgress,
    TransferReceived, TransferSent, Transfers,
};
pub use transport::{EnsembleTransportAppExt, TransportBackend};
pub use types::*;
/// An `Instant` that also works on wasm. Every packet is stamped with one at the socket seam.
pub use web_time::Instant;

/// Core plugin that sets up the ensemble lobby and participant systems.
///
/// Add this plugin to your app alongside a platform backend plugin (e.g.
/// `BevyEnsembleSteamPlugin`). It registers the internal message types and
/// systems that manage lobby participants.
///
/// # Example
///
/// ```rust,ignore
/// App::new()
///     .add_plugins((DefaultPlugins, EnsemblePlugin))
///     .add_plugins(BevyEnsembleSteamPlugin::default())
///     .register_ensemble_message_type::<MyMessage>()
///     .run();
/// ```
pub struct EnsemblePlugin;

/// System sets exposed by [`EnsemblePlugin`] so backends and games can order work around
/// the packet-receive boundary.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EnsembleSet {
    /// The backend system that pulls bytes off the socket and dispatches them as
    /// [`ReceivedEnsembleMessage`](crate::ReceivedEnsembleMessage)s. Each transport backend
    /// puts its receive system in this set and runs it in [`PreUpdate`], so every
    /// [`Update`] reader — core handlers and game systems alike — sees a packet the same
    /// frame it arrives rather than a frame later. Order a system relative to this set to
    /// tighten it further if needed.
    ReceivePackets,
}

impl Plugin for EnsemblePlugin {
    fn build(&self, app: &mut App) {
        session::register_session_messages(app);
        // A client verifies its host's protocol and nobody else's. Pinned outside the sorted
        // index space, so it decodes on a peer whose other indices disagree with ours.
        messages::register_handshake::<handshake::ProtocolHandshake>(
            app,
            "bevy_ensemble/ProtocolHandshake",
            MessageAuthority::HostOnly,
        );

        app.init_resource::<EnsembleMessageRegistry>()
            .init_resource::<registry::RefusedPackets>()
            .init_resource::<ping::PeerTimeout>()
            .init_resource::<ping::OutstandingPings>()
            .init_resource::<ping::HeardFrom>()
            .init_resource::<outbound::OutboundBatches>()
            .init_resource::<MaxLobbyPlayers>()
            .init_resource::<LobbyMetadata>()
            .add_message::<StartHosting>()
            .add_message::<systems::LobbyStateUpdate>()
            // Roster changes are the host's to make: a client accepts them only from its host.
            .register_control_message_type::<SyncLobbyParticipant>(
                "bevy_ensemble/SyncLobbyParticipant",
                MessageAuthority::HostOnly,
            )
            .register_control_message_type::<RemoveLobbyParticipant>(
                "bevy_ensemble/RemoveLobbyParticipant",
                MessageAuthority::HostOnly,
            )
            // Pings go both ways; they are control traffic all the same, so the relay will not
            // carry one.
            .register_control_message_type::<ping::EnsemblePing>(
                "bevy_ensemble/Ping",
                MessageAuthority::Any,
            )
            .register_control_message_type::<ping::EnsemblePong>(
                "bevy_ensemble/Pong",
                MessageAuthority::Any,
            )
            // Who is connected how is the host's to say: it is the only peer that can see.
            .register_control_message_type::<link_report::ParticipantLinks>(
                "bevy_ensemble/ParticipantLinks",
                MessageAuthority::HostOnly,
            )
            // Only a host may close its lobby for everyone.
            .register_control_message_type::<migration::LobbyClosed>(
                "bevy_ensemble/LobbyClosed",
                MessageAuthority::HostOnly,
            )
            .add_message::<migration::HostChanged>();
        // Everything the host says about the lobby itself is applied in the order it was said;
        // see `LobbyStateUpdate`.
        {
            let mut registry = app.world_mut().resource_mut::<EnsembleMessageRegistry>();
            registry.route_as_lobby_state::<SyncLobbyParticipant>();
            registry.route_as_lobby_state::<RemoveLobbyParticipant>();
            registry.route_as_lobby_state::<migration::LobbyClosed>();
        }
        app.add_observer(migration::on_host_lost)
            .add_observer(migration::on_new_host_named)
            .add_observer(migration::on_participant_departed)
            .add_observer(migration::on_seat_link_lost)
            .add_systems(First, migration::finish_closing_lobbies)
            .add_systems(
                Update,
                (
                    migration::run_host_migration_clocks,
                    migration::take_back_a_silent_host,
                    migration::close_lobbies,
                ),
            )
            .add_observer(observers::on_lobby_client_removed)
            .add_observer(handshake::replay_held_packets)
            // Everything encoded during the frame leaves as one packet per peer and channel.
            .add_systems(Last, outbound::flush_outbound)
            .add_systems(
                Update,
                (
                    handshake::announce_protocol,
                    handshake::verify_protocol,
                    handshake::verify_promoted_peers,
                    systems::spawn_host_lobby,
                    systems::apply_lobby_visibility_requests.after(systems::spawn_host_lobby),
                    systems::publish_host_uuid,
                    systems::add_host_lobby_participant,
                    systems::sync_host_lobby_participant_identity,
                    systems::add_remote_lobby_participants,
                    systems::sync_existing_participants_to_new_lobby_clients
                        .after(systems::add_remote_lobby_participants),
                    systems::broadcast_changed_lobby_participants
                        .after(systems::add_remote_lobby_participants),
                    systems::apply_lobby_state,
                    ping::arm_peer_liveness,
                    ping::send_pings,
                    // Packets are drained in PreUpdate (see `EnsembleSet::ReceivePackets`),
                    // so these Update handlers already see this frame's pings/pongs.
                    ping::respond_to_pings,
                    ping::receive_pongs,
                    // Anything heard this frame — decoded in PreUpdate, or reported by the
                    // backend's transport — ends the silence this frame added to.
                    (
                        ping::tick_silence,
                        ping::hear_peers,
                        ping::detect_dead_peers,
                    )
                        .chain()
                        .after(ping::arm_peer_liveness),
                ),
            )
            .add_systems(
                Update,
                (
                    link_report::send_link_reports,
                    // After the roster, so a report names participants this frame's roster
                    // changes have already added or removed.
                    link_report::receive_link_reports.after(systems::apply_lobby_state),
                ),
            );

        // The diagnostics panel (+ its condition simulator and metrics) is opt-OUT:
        // installed automatically since the `netdebug` feature is on by default (release
        // included). It starts closed — press the toggle key (F3) to open it — and the
        // simulator sits on `NetPreset::Off` until you pick a profile in the panel, so it
        // does nothing until asked. To customize (key, look, starting preset, start visible),
        // add your own `NetDebugPlugin` *before* `EnsemblePlugin`; the guard below then
        // steps aside. To drop it entirely, build with `default-features = false`.
        //
        // (Metrics-only builds — `netmetrics` without `netdebug` — stay opt-in: add
        // `NetMetricsPlugin` yourself. `NetDebugPlugin` pulls the metrics in on its own.)
        #[cfg(feature = "netdebug")]
        if !app.is_plugin_added::<netdebug::NetDebugPlugin>() {
            app.add_plugins(netdebug::NetDebugPlugin::default());
        }
    }
}
