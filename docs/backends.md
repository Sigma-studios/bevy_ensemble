# Writing a Platform Backend

`bevy_ensemble` defines the lobby model and message system, but relies on **platform backend** crates for actual network transport. This guide describes the contract that a backend must fulfill.

## Overview

A backend plugin is responsible for:

0. **Claiming the transport** (call `app.claim_transport("my_crate_name")` first — see below)
1. **Creating lobbies** on the platform (observe `RequestLobby` + `Host` entities)
2. **Joining lobbies** via platform-specific mechanisms
3. **Managing the lobby lifecycle** (`PendingLobby` to `Lobby` promotion)
4. **Sending packets** (observe `SerializedLobbyPacket` entity events)
5. **Receiving packets** (call `decode_ensemble_packet` when bytes arrive)
6. **Tracking connections** (spawn and manage `LobbyClient` entities)
7. **Setting player identity** (insert `LocalMultiplayerPlayerId` resource)

## Claiming the Transport

Every backend observes the same outbound event, so an app holding two of them encodes each message
once and sends it twice — once down each wire. Nothing downstream detects the duplicate; the
session just behaves strangely.

So a backend claims the transport as the first thing it does in `build`:

```rust,ignore
use bevy_ensemble::EnsembleTransportAppExt;

impl Plugin for MyBackendPlugin {
    fn build(&self, app: &mut App) {
        app.claim_transport("my_backend_crate");
        // ... everything else
    }
}
```

A second claim panics and names both backends. The name is what that message calls you, so use the
crate name. Game code can read the winner back out of the `TransportBackend` resource.

Two backends in one graph is nearly always a pair of cargo features that ought to be mutually
exclusive rather than additive.

## Required Components

When a remote player connects to a hosted lobby, the backend must spawn an entity with:

| Component | Purpose |
|-----------|---------|
| `LobbyClientPlayerUuid(uuid)` | Maps this connection to a `PlayerUUID` |
| `LobbyParticipantOf(lobby)` | Links this client to the lobby entity |

Then, once the connection is fully established, add `LobbyClient` to promote the entity and trigger participant creation.

The core systems will automatically:
- Create a `LobbyParticipant` for the new client
- Sync existing participants to the new client
- Broadcast the new participant to all other clients

## Lobby Lifecycle Management

### Host Creation Flow

1. Observe entities with `Added<RequestLobby>` and `Host`.
2. Initiate platform lobby creation asynchronously, for as many players as the core's
   `MaxLobbyPlayers` resource says (read it now, not at plugin build: a game may set it later).
   Clamp it to what the platform allows; `0` means as many as that.
3. On success:
   - Remove `PendingLobby` and `RequestLobby` components.
   - Add `Lobby` component.
   - Add any platform-specific components (e.g. `LobbySteamId`).
   - Insert `LocalMultiplayerPlayerId` with the local player's real UUID.
4. On failure:
   - Despawn the entity.
   - Remove `LocalMultiplayerPlayerId` resource.

### Client Join Flow

1. Handle platform-specific join requests (messages, overlay callbacks, etc.).
2. Spawn an entity with `PendingLobby`.
3. Perform any handshake with the host.
4. On success:
   - Remove `PendingLobby`.
   - Add `Lobby`.
   - Insert `LocalMultiplayerPlayerId` with the local player's real UUID.
5. On failure:
   - Despawn the entity.

## Sending Packets

Add an observer for `SerializedLobbyPacket`:

```rust,ignore
fn send_packet(
    packet: On<SerializedLobbyPacket>,
    // ... your platform client resource, lobby queries, etc.
) {
    // Determine the target(s) based on the entity:
    // - If triggered on a host lobby entity: send to all remote members
    // - If triggered on a client lobby entity: send to the host
    // - If triggered on a LobbyClient entity: send to that specific client
    
    send_bytes_to_remote(target, &packet.packet);
}
```

## Receiving Packets

When bytes arrive from the network, call `decode_ensemble_packet`:

```rust,ignore
use bevy_ensemble::{decode_ensemble_packet, PlayerUUID};

fn read_incoming_messages(world: &mut World) {
    // Poll your platform for incoming packets
    let packets: Vec<(PlayerUUID, Vec<u8>)> = poll_network();
    
    for (sender_uuid, data) in packets {
        decode_ensemble_packet(world, Some(sender_uuid), &data);
    }
}
```

This will deserialize the packet and write the appropriate `ReceivedEnsembleMessage<T>` to the world's message buffer.

## Disconnection Handling

When a remote player disconnects from a hosted lobby:

1. Close the platform-level connection.
2. Broadcast a `RemoveLobbyParticipant` message so clients remove the participant:
   ```rust,ignore
   commands.entity(lobby_entity).trigger(move |entity| LobbyMessage::<RemoveLobbyParticipant> {
       entity,
       message: RemoveLobbyParticipant { player_uuid, reason: SeatRemoval::Left },
   });
   ```
3. Despawn the participant entity on the host.
4. Despawn the `LobbyClient` entity.

When the host disconnects (detected on the client side):

1. Close the platform-level connection.
2. If the lobby is `Reconnectable` or `HostMigratable`, and promoted, trigger `HostLost` on it
   instead of despawning; see below. Otherwise despawn the client's lobby entity.

A connection that failed is not a player who left. A backend that can connect to a member again
reports it as such and lets the core keep the session; see *Reconnecting a Broken Link*.

Never notify a seat that it was removed when it is removed *with* its lobby: that is the host leaving,
not a kick. A relationship despawns its sources after itself, so by the time a seat's removal is
observed, check that its lobby is still `(Lobby, Host)`.

## Host Migration (optional)

A backend whose platform has a party that decides who hosts — a signalling server, Steam's lobby
owner — can let a lobby outlive its host. The core does the waiting, the promotion, the following and
the re-verification; the backend reports what its platform says:

| When | The backend |
|------|-------------|
| The platform says the lobby will survive its host | inserts `HostMigratable { successor_within, reach_within }` on the lobby entity |
| Its transport says the host is gone | triggers `HostLost` on a promoted migratable lobby, instead of tearing down |
| The platform names the new host | points its transport at it — or, on the new host, opens a connection to every member — then triggers `NewHostNamed { previous, new_host, members }` on the lobby, **before** letting anything from the new host through |
| On the new host, a member connects | spawns its `LobbyClient` seat as for a join; the core finds the existing participant |
| The platform says a member left while there was no host to say so | triggers `ParticipantDeparted` on the lobby |
| The host writes `CloseLobby` | nothing, or tells its platform the lobby is over; the core announces it and writes `LeaveLobby` on the next frame |

`successor_within` should outlast however long the platform takes to notice a host is gone.
Lobbies without `HostMigratable` behave exactly as before, so a backend that does none of this is
unaffected.

The WebRTC backend is a worked example. The signalling server is the platform. `LobbyMigratable`
brings `HostMigratable`, sized from the server's idle timeout. A host's data channel closing brings
`HostLost`. On `HostChanged`, the new host calls `connect_peer` for every member and spawns
`PendingWebrtcLobbyClient` seats, and a follower rewrites `LobbyHostUuid` before the new host's
offer is judged; both then trigger `NewHostNamed`. `PlayerLeft` with no seat to despawn brings
`ParticipantDeparted`. When a platform notice and the core can both end a client's lobby on the same
frame, check that the lobby still exists when the teardown is applied, so `LobbyLeft` is written
once.

The Steam backend is the other worked example. The arbiter is the lobby owner, read with
`lobby_owner()` every frame rather than taken from callbacks, whose order Steam does not promise.
The backend triggers `HostLost` only while the pinned host is still the owner. Once Steam names
somebody else, the backend repins and triggers `NewHostNamed` in the same frame. A platform with no
channel of its own to say "closed" can use shared state instead. Steam marks the lobby data, so a
member that sees the host leave first does not take the lobby over.

## Reconnecting a Broken Link (optional)

Most connections that fail fail between two peers that are both still in the lobby: a DTLS or SCTP
error, a Wi-Fi drop, a path no ICE restart could restore. The platform still lists both, so nobody
will name a successor; ending the session over it costs a player their place for nothing. A backend
whose host can open a new connection to a member at any time can have the core hold the place
instead:

| When | The backend |
|------|-------------|
| A lobby is promoted, hosted or joined | inserts `Reconnectable { within }` on the lobby entity |
| On the host, a seated client's connection fails | triggers `SeatLinkLost` on its `LobbyClient` seat, instead of despawning it |
| On the host, a participant is `AwaitingSeat` and has no seat | connects to it again and spawns a seat as for a join; the core finds the existing participant |
| On the client, the host's connection fails | triggers `HostLost` on the lobby, as for a migratable one |
| On the host, a seat is removed with `HeldSeat` on it | closes the connection, sends no removal notice |

The core does the rest. `SeatLinkLost` removes the seat quietly — `HeldSeat` on it tells every
removal observer that nobody left — and holds the participant as `AwaitingSeat` for `within`; the
liveness check reports a silent client the same way. `HostLost` on a reconnectable lobby waits as
`AwaitingHost` with the old host as its own successor (`AwaitingHost::is_reconnect`), drops the link
state, and is ended by the same handshake that ends a migration. No `HostChanged` is written. If
nobody reconnects in time the seat is dropped as `SeatRemoval::TimedOut`, and the client leaves —
or, in a migratable lobby, goes on to wait for a successor.

The WebRTC backend is the worked example: `BevyEnsembleWebrtcPlugin::reconnect_within` (20 s, `None`
to opt out) marks every lobby, `poll_socket_peers` reports the failures, and `redial_held_seats`
offers again every five seconds while a seat is held. The socket closes a connection the moment it
reports it over, so the other end hears at once, and tells a new connection from an ICE restart by
the DTLS fingerprint in the offer: a host's new offer replaces whatever the client still held.

## Connection State and ICE Restart

`bevy_ensemble_sockets` reports each peer through `EnsembleSocket::update_peers` as a
`PeerState`, in this order over a connection's life:

| State | Meaning | What the WebRTC backend does |
|-------|---------|------------------------------|
| `Connecting` | A connection exists; offer/answer and gathering are under way. Reported once, first. | Logs it. |
| `Connected` | The reliable data channel is open. | Logs it; the handshake takes it from here. |
| `Reconnecting` | ICE lost the path (Wi-Fi to cellular, a NAT rebinding) and is restarting. The data channels are still open; sends are queued by SCTP and delivered once a new pair is nominated. | Logs it, keeps everything: the host keeps the `LobbyClient`, the client keeps its lobby. |
| `Disconnected` | A connection that was open has ended — or was replaced by a new one from the same peer. The socket has closed it. | Host: `SeatLinkLost` on the `LobbyClient` (a seat still connecting is despawned). Client: if it was the host, triggers `HostLost` on a joined reconnectable or migratable lobby, and otherwise despawns the lobby (`LobbyLeft { HostGone }`). |
| `Failed` | Over for good: no pair ever worked, or a restart found none within `ICE_RESTART_TIMEOUT` (15 s) or `MAX_ICE_RESTARTS` (3). The socket has closed it, and nothing more is reported about it. | Same as `Disconnected`, plus `LobbyJoinFailed` with a reason for a join that failed. |

Only the side that made the original offer restarts ICE — in this protocol, the host — because a
restart *is* a new offer and a client's offers are refused. The host's ICE agent notices the loss
and sends an offer with `ice_restart` through the signalling server; the client answers it as it
would the first one, and reports `Reconnecting` while its own ICE is disconnected. Nothing new
crosses the signalling server for this: a second `PeerSignal::Offer` on an existing connection
is a renegotiation. `EnsembleSocket::restart_ice(peer)` asks for one explicitly — a "reconnect"
button — and `connected_peers()` includes reconnecting peers, so that pings and inputs keep
flowing through the window that decides whether the session survives.

A backend built on another transport has no obligation to restart anything, but should report
the same states with the same meanings, and in particular should not report `Disconnected` for a
loss it is about to recover from.

## Liveness

The core times a peer out after `PeerTimeout` (10 s by default) of hearing **nothing** from it.
`PeerSilence` on the peer's entity is how long that has been. Every packet passed to
`decode_ensemble_packet` counts, so a backend that does nothing more gets liveness from whatever
its peers' apps send, the core's own pings included. That transport drops a peer whose app has
stopped running frames, however healthy its connection.

A transport that can hear a peer below its app should say so. Mark each peer it heard from in the
`HeardFrom` resource, once per frame, before `Update`. A keepalive answered without the app, or bytes
received but not yet read, both count. The WebRTC backend does this from `read_peer_messages`. Its
socket pings every peer four times a second (`EnsembleSocket::send_keepalives`), answers pings in
the data channel's message handler, and reports everything it heard through `take_heard`. A browser
still delivers network events to a tab in the background, so a player whose tab is hidden keeps
their seat.

A transport that puts keepalives on the same channel as game packets can use the two type indices in
`TRANSPORT_KEEPALIVE_INDICES`. The registry never gives them to a message. A keepalive that reaches
the decoder anyway is dropped silently.

When a host removes a seat for a reason, insert `SeatRemoval` on the `LobbyClient` before
despawning it. The removal message carries the reason, and the removed client leaves with the
matching `LobbyLeftReason`. A backend that sends its own removal notice should read the reason the
same way.

## Message Registration

If your backend uses internal messages for handshaking or protocol purposes, register them as ensemble message types:

```rust,ignore
impl Plugin for MyBackendPlugin {
    fn build(&self, app: &mut App) {
        app.register_ensemble_message_type::<MyHandshakeMessage>("my_backend/handshake");
    }
}
```

This allows them to flow through the same serialization pipeline.

## Reference Implementation

See `bevy_ensemble_steam` (`crates/bevy_ensemble_steam/`) for a complete implementation that handles:
- Steam lobby creation and joining
- P2P networking with Steam's networking API
- Overlay-initiated joins
- Handshake protocol for connection readiness
- Connection reconciliation and stale client cleanup
