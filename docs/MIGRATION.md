# Migration

One section per phase of the netcode overhaul, in the order they landed. Each names what broke,
what to change in a consumer, and why. Both peers of a session must be built from the same
commit; the join handshake enforces it from phase E2 onward.

## A network line in the log

New, and opt-in: `NetSummaryPlugin` logs the connection type, round trip, loss and bytes at an
interval and when a peer goes. See *A line in the log* in `diagnostics.md`.

## Large transfers

New, and opt-in: `TransferPlugin` and `SendTransfer` send what does not fit a message, with progress,
flow control and a size limit. See *Sending Something Large* in `messaging.md`. It registers a
message, so every build in a lobby must have it.

## A relay with a filter and a rate

New, and opt-in: `register_relayed_message` and `RelayMessage`, for what the host passes on to some
of the players only. See *Relaying to Some* in `messaging.md`. It registers a message, so every build
in a lobby must have it.

## A resource the host owns

New, and opt-in: `HostOwnedPlugin<T>` keeps a resource the same as the host's on every peer, in place
of a message, its resends and its late joiners written by hand. See *Values the Host Owns* in
`messaging.md`. Adding it registers a message, so every build in a lobby must have it.

## Lobbies say more in the list

`LobbyMetadata` is a resource of short texts about the hosted lobby, listed to everybody: see *What a
Lobby Says in the List* in `lobbies.md`. A game that hid such a thing in its host name can stop. On
WebRTC, deploy the server first; an older server or client loses nothing it had.

- **Breaking** for code that builds one by hand (a test): `PublicLobbyInfo` has a new field,
  `metadata`, and a `Default` to fill it with (`..default()`). `SteamLobbySummary` has it too.

## The Steam plugin starts without Steam

Steam only, and **breaking** for a game that caught the panic. `BevyEnsembleSteamPlugin` panicked
when Steam did not answer. It now logs why, inserts `SteamUnavailable` (which displays as the
reason) instead of `Client`, and answers every host or join with `LobbyJoinFailed`.

- Replace a `catch_unwind` around `add_plugins` with a look at `SteamUnavailable` after it.
- Code of the game that takes `Res<Client>`, or reads it while building, must not run without it.

## A Steam invite accepted inside a lobby is followed

Steam only. An invite accepted while hosting joined without leaving, which left the player in two
lobbies, and one accepted as a client was ignored. Both now leave the current lobby
(`LobbyLeft { Left }`) and join the other one a frame later. `JoinSteamLobby` and `JoinLobby` are
ignored while hosting, as they already were as a client: send `LeaveLobby` first. A lobby that was
still being created or joined when the player gave up is left when Steam answers.

## A join link can wait

Nothing to change. `JoinFromUrlPlugin` joined in `Startup`; it now joins in the first `Update`, in
the new system set `JoinFromUrlSystems`. Give the set a run condition (the player has a name) and
the link is followed once, on the first frame it holds.

## A stored value that cannot be read is set aside

Nothing to change. `PersistedResourcePlugin` wrote the default over a value it could not read back,
which destroyed it. The old value is now moved to `<key>.unreadable` first, and
`Storage::set_aside(key)` does the same for a game that reads its `Storage` itself.

## Keep-alives run on the real clock

WebRTC only; nothing to change. A client told the signalling server it was there on `Time`, which a
pause stops and a slow frame rate stretches, so a paused host was unlisted after a minute and closed
after five. It is `Time<Real>` now.

## F3 is a diagnostics panel, and takes the game's look

The network overlay is now a panel with graphs of the frame time and the ping, alerts in words, and
the old text and presets on its second view (**Advanced**, or Shift + the toggle key). See
[`diagnostics.md`](diagnostics.md).

- `NetDebugPlugin`, `NetDebugConfig` and `NetDebugExtras` work as before; nothing to change unless
  you built `NetDebugPlugin` as a struct literal, which has a new field, `style`.
- **New:** `bevy_ensemble::diagnostics`: `DiagnosticsStyle` (fonts, colours, size, place, and hooks for
  shapes and buttons of the game's own), `DiagnosticsSystems::Keys` (a run condition for the toggle
  key), `Diagnostics` (open it from code), `DiagnosticsAlerts`, `PeerLabel`, `SimulationTime`.
- The panel opens on its graphs, not on the text. A game that read the overlay's text node, or hid
  the panel to draw its own, uses the style instead.
- `netdebug` now also switches on `bevy/bevy_render`, `bevy/bevy_core_pipeline` and
  `bevy/bevy_window` (it had the first two through `bevy_ui_render`), and natively names `wgpu`, at
  Bevy's version, for its timestamp queries. An app without a renderer has the panel's counters and
  nothing to draw them on, as before.
- **New feature:** `netdebug_3d`, off by default. Turn it on in a game drawn with Bevy's 3D renderer:
  it needs `bevy/bevy_pbr`, and tells the sun's shadow maps from the solid objects on the graphics
  card's graph.
- If you tried the panel before it was released: the graphics card's time has six parts instead of
  four, so `DiagnosticsStyle::gpu_parts`, `DiagnosticsColors::parts` and `FrameParts::gpu` are arrays
  of six (shadows, solid objects, see-through ones, other cameras, effects, interface).
- The route line says "no one connected" instead of a dash that Bevy's default font does not have.

## Steam lists every public lobby of the game, friends' first

**Breaking** for a game on the Steam backend. A `Public` lobby is now Steam's `Public` (it was
`FriendsOnly`), and discovery is a worldwide Steam lobby search instead of friends' lobbies only:
`PublicLobbies` holds every public lobby of the game, friends' first, then nearest first.

- `BevyEnsembleSteamPlugin` has a new field, `game` (as `BevyEnsembleWebrtcPlugin::game`):
  written into every hosted lobby's data (`GAME_LOBBY_KEY`) and required of every listed one.
  Set it — on the shared test app 480 an empty `game` lists every Spacewar lobby in the world.
- The host also publishes its Steam name (`HOST_NAME_LOBBY_KEY`), which the listing shows.
- `SteamFriendLobbies` / `SteamFriendLobbySummary` are now `SteamLobbies` / `SteamLobbySummary`
  (with `member_limit` and `friend`). `RefreshLobbies` searches again.
- `Private` is unchanged: Steam's `Private`, in no search, joined by invite.

## The lobby size is the core's

**Breaking** for a game that set `BevyEnsembleWebrtcPlugin::max_players`: the field is gone. The
lobby size is now one core resource, `MaxLobbyPlayers` (default 8, as before), that every backend
reads when it creates a lobby. Set it once, before or after `EnsemblePlugin`:

```rust,ignore
app.add_plugins(EnsemblePlugin)
    .insert_resource(MaxLobbyPlayers(16))
    .add_plugins(BevyEnsembleWebrtcPlugin { server_url, game, ..default() });
```

Steam no longer creates every lobby for 8 (`MAX_LOBBY_PLAYERS` is gone): it uses the same
`MaxLobbyPlayers`, capped at Steam's 250 (`STEAM_MAX_LOBBY_MEMBERS`, `steam_lobby_size`), and a
listed lobby shows the size its host made it instead of this peer's own. The signalling server still caps a WebRTC lobby at 64. Why: a
game that builds either backend says how big its lobbies are in one place, and Steam lobbies
stopped turning players away at 8.

## The server pings a silent connection

Server only; nothing to change in a consumer, and no protocol change. A connection silent for 45 s
is sent a WebSocket Ping and kept while anything — a Pong included — arrives within the 60 s idle
timeout, so a client whose frame loop is frozen (a hidden tab, a minimised window) no longer loses
signalling, and its lobby, after a minute. Two safeguards come with it: a host that has sent no
application message for 60 s is left out of `LobbyList` (still joinable by code) until it does,
and a connection with no application message for 5 minutes is closed regardless. New `Limits`
fields `ping_after`, `unlist_after` and `app_silence_timeout`; see *Silent connections* in
`deploying.md`. A game that left a lobby on a quiet host from its own watchdog keeps doing so; one
that relied on the server to end a frozen host's lobby after a minute now waits up to five.

## Private lobbies

A lobby can be hosted unlisted — out of every server browser, joined only through its code or a
`?room=` link — and the host can switch it either way while it runs. Nothing breaks: a game that
changes nothing hosts listed lobbies exactly as before. See *Public and Private Lobbies* in
`lobbies.md`.

- **New in the core:** `LobbyVisibility` (a component, `Public` or `Private`), the
  `SetLobbyVisibility` request, and `StartHosting::private()` / `StartHosting { visibility }`.
  `StartHosting` became a struct with a field; a constant of the same name keeps
  `writer.write(StartHosting)` building and meaning a listed lobby. Code that *matched* on the unit
  struct, or derived from it, is the only thing that can notice.
- **WebRTC:** a new capability, `CAPABILITY_LOBBY_VISIBILITY`: two client messages and one server
  message, appended (`CreateLobbyWithVisibility`, `SetLobbyListed`, `LobbyListed`). The client
  sends them only to a server whose hello offers the bit, and the server sends `LobbyListed` only to
  a client that declared it. Against a server older than this, a private lobby is hosted listed,
  with a warning, and its `LobbyVisibility` is put back to `Public`. **Deploy the server** (see
  `deploying.md`) for private lobbies to be private; every older client keeps working against it.
- **Steam:** `Public` was `FriendsOnly`, as every Steam lobby was (Steam's `Public` since "Steam
  lists every public lobby of the game"); `Private` is Steam's `Private`.
- **Loopback:** nothing to do; the core keeps the component.

## webrtc-rs 0.21 on native

`bevy_ensemble_sockets`' native backend is on webrtc-rs 0.21, the async layer over the sans-I/O
`rtc` core, instead of 0.17. The web backend is the browser's own WebRTC and did not change.
Nothing on the wire changed, and neither did any API here; what a game notices:

- **Drop any patch of the 0.17 crates.** 0.17 parsed a FORWARD-TSN chunk to the end of the packet,
  so one bundled ahead of other chunks — how a browser sends it — dropped the whole packet, SACK
  and DATA with it, between a browser and a native peer. A game that patched `webrtc-sctp` for it
  removes the patch; `rtc-sctp` reads each chunk within its own length. The relay in `server`
  still uses the `turn` 0.17 crate, which is separate from the peer connection.
- **Host candidates on container and VM bridges are no longer offered, rather than no longer
  gathered.** 0.21's driver binds every interface itself (and again on an ICE restart, so a restart
  after a network change gathers on the interfaces that exist then), and its `SettingEngine` has no
  interface filter, so `interfaces::gathers_from` is applied to the candidates sent to the peer.
  The bridge sockets still exist locally; nothing remote is told about them.
- **A relayed session's report counts its STUN checks.** 0.17 left the pair counters at zero; the
  report now says, per pair, how many checks were sent and answered each way.
- **Patch webrtc and rtc to connect at full speed.** 0.21.1 opens a data channel about 400 ms
  later than its round trips allow: five steps of bringing a connection up each wait for an
  unrelated timer (the ClientHello, ICE nomination on both sides, a trickled candidate, the SCTP
  INIT). Sigma-studios/webrtc's `fix/connect-latency` branch fixes them, with `rtc` in its
  submodule. A `[patch]` only applies in the final workspace, so a game adds both, from the same
  rev, since this crate uses `rtc` directly and a second copy would not share its types:

  ```toml
  [patch.crates-io]
  webrtc = { git = "https://github.com/Sigma-studios/webrtc", rev = "a0629c2" }
  rtc = { git = "https://github.com/Sigma-studios/webrtc", rev = "a0629c2" }
  ```

## Bevy 0.20

Every crate is on Bevy 0.20, which needs rustc 1.97.1. Nothing on the wire changed, and neither
did any of this crate's own types; what a game notices is Bevy's own migration
(<https://bevy.org/learn/migration-guides/0-19-to-0-20/>), and three things here:

- **Observers:** `On<Add, Lobby>` is `On<Add<Lobby>>` now, and the same for `Insert`, `Remove`,
  `Despawn` on any of this crate's components (`LobbyClient`, `AwaitingHost`,
  `HandshakeVerified`, …).
- **The net-debug overlay's preset buttons** are `ui_widgets::Button`s, applied on
  `Activate` (on the press, as before) rather than read from the deprecated `Interaction`. They
  are pressed through UI picking, so `netdebug` now switches on `bevy/bevy_ui_widgets` and
  `bevy/ui_picking` (both already in Bevy's default features). An app built without
  `DefaultPlugins` adds `UiWidgetsPlugins` and the picking plugins itself, or the buttons do
  nothing; the toggle key works either way.
- **Steam:** `bevy-steamworks` has no Bevy 0.20 release yet, so `bevy_ensemble_steam` takes the
  port in its upstream PR #95 by git rev (`extrawurst/bevy_steamworks@8882c209`), which changes
  only the Bevy version. A game that names `bevy-steamworks` itself takes the same rev, or cargo
  builds two of it. Back to crates.io once 0.18 is published.

## A native build's log is kept in a file

`session_log_layer(game)` is a `LogPlugin::custom_layer` that writes everything the console gets to
`session.log`, beside the relay reports (`session_log_path(game)` says where), and keeps the run
before as `session.previous.log`. Opt in from the game's `LogPlugin`:
`custom_layer: |_| bevy_ensemble_webrtc::session_log_layer("my-game")`. On the web it is `None`:
the browser console already keeps the log. Written because the side of a session that saw what
went wrong is often a native host on somebody else's machine, launched from no terminal.

## A broken link is made again, and the player keeps their place

A connection that failed used to end the session for that player, while both ends were still in
the lobby: the host removed the seat (and with it whatever the game kept on the player), and the
client either left or, in a migratable lobby, waited up to ninety seconds for a successor that the
server was never going to name — playing on alone, since nothing was arriving from the host. Now a
`Reconnectable` lobby holds the seat and the host connects to the client again. See *Reconnecting a
Broken Link* in `backends.md`.

- **WebRTC: on by default.** `BevyEnsembleWebrtcPlugin::reconnect_within` is 20 s; `None` restores
  the old ending. A host and a client must both be on this build for it to work; an older peer ends
  the link as before.
- **New in the core:** `Reconnectable`, `SeatLinkLost`, `HeldSeat`, `AwaitingHost::is_reconnect`.
  A client waiting for its host to come back is `AwaitingHost` with `successor == Some(previous)`.
  It sends nothing and no `HostChanged` follows; the component goes when the host is reached again.
  On the host, the participant is `AwaitingSeat` meanwhile, and its new seat is a `MigratedSeat`.
- **A game should not play through `AwaitingHost`.** Nothing from the host can arrive: hold the
  clock and say so on screen. The ticked bridge holds it for you.
- **A layer that keys per-peer state on the seat** sees the seat removed and a new one added for the
  same uuid. `HeldSeat` on the removed seat tells it apart from a departure.
- **The liveness timeout on a host** now reports `SeatLinkLost` rather than despawning the seat as
  `SeatRemoval::TimedOut`; a lobby that is not reconnectable still gets the old removal.
- **Sockets:** a connection reported `Disconnected` or `Failed` is closed by the socket at that
  moment, and an offer with a new DTLS fingerprint from a peer this side answered replaces the old
  connection (reported `Disconnected`, then `Connecting`) instead of being applied as an ICE
  restart. A backend no longer needs to `disconnect_peer` after a loss.
- **Loopback:** `set_reconnection(Some(Reconnectable))`, and `break_link(peer)` for a connection
  failing at both ends; `reconnect(peer)` is the host reaching it again.

## Storage is a resource, and kept natively too

`PersistedResourcePlugin` (and `PlayerDataPlugin::persisted`) used to write to the page's local
storage on the web and do nothing anywhere else. Where things are kept is now a `Storage` resource
the game inserts, and natively it is a file per key.

- **Insert `Storage::platform()` in `main`**, before the plugins. Without one nothing is kept, on
  the web as well — on purpose, so that a test building a game's plugins never reads or writes the
  developer's own settings. A test about keeping things inserts `Storage::in_memory()`.
- Keys are `<game>.<name>`, as they already had to be. The web keeps them under the same keys as
  before, so nothing a player has stored is lost. Natively the value goes to
  `<config>/<game>/<name>`, `<config>` being `$XDG_CONFIG_HOME`, else `%APPDATA%`, else
  `~/.config`.
- A game that kept its own settings beside this one can read and write through the same
  `Storage`: `Storage::of(app)` while building a plugin, `Res<Storage>` in a system.

## Relay reports are kept in a file

A `RelayReport` used to be logged and written as a message, and keeping it anywhere a player could
find it was each game's job; run-2d did, and nobody else did. A native build now appends every
report to a file itself, under the platform's log directory in a folder named after the plugin's
`game` id — `relay_log_path(game)` says where. It cannot be turned off. The web build is
unchanged: the browser console keeps the warning.

- A game that kept its own copy should drop it, or each report is written twice.
- The file names the other peer by uuid, which is all this crate knows them by. The message is
  still written, for a game that wants to do more with it.

## Durations, not seconds

Times were bare `f64`/`f32` seconds or milliseconds, with the unit only in a name or a doc comment.
Every consumer converted by hand: one cast to `f32`, one went straight back to a `Duration`, and a
scoreboard wrote `* 1000.0`. They are `std::time::Duration` now. The wire format is unchanged
(integer microseconds), so this is not a protocol change.

- `PeerRtt`, `PeerWireRtt`, `PeerReliableRtt`, `PeerRttJitter` and `PeerSilence` hold a
  `Duration`. The smoothing is still done in `f64` internally and converted when published, ten
  times a second per peer.
- `ParticipantLink { rtt, wire_rtt }` are `Duration`s.
- `NetSimConfig { delay, jitter }` replaces `delay_ms` / `jitter_ms`. `NetSimClock::Manual`,
  `advance` and `set` take a `Duration`.
- The new `Cadence` is a countdown that keeps its phase. The backends' repeating timers used to
  restart from zero each time they fired, losing a frame's overshoot every period: ten pings a
  second came out as seven and a half at 30 fps. Pings, link reports and the WebRTC and Steam
  handshakes now run on it.
- The signalling server rounds the idle timeout it announces up rather than down.

**What to change**
- Read `.0.as_millis()` or `.0.as_secs_f64()` where you read the `f64`.
- Construct `PeerSilence(Duration::ZERO)` (or `default()`).
- Rename `delay_ms` / `jitter_ms` to `delay` / `jitter` and give them `Duration`s.

## Protocol v3 — liveness is the connection's, not the app's

A peer was alive while its app answered pings, and an app answers from its frame loop. A browser
stops that loop entirely for a tab in the background, and a long load or shader compile stalls it
natively. So a player who looked away for five seconds lost their seat, on a connection that was
fine. The host told them they had been kicked.

- **A peer is alive while anything is heard from it.** Every decoded packet counts. A transport can
  also report peers it heard below the app through the new `HeardFrom` resource. The WebRTC socket
  does: it sends keepalives four times a second (`EnsembleSocket::send_keepalives`), answers them
  from the data channel's message handler, which a browser still runs in a hidden tab, and reports
  them with `take_heard`. Its keepalives travel under two newly reserved type indices,
  `TRANSPORT_KEEPALIVE_INDICES`. That reservation is why `PROTOCOL_VERSION` is 3.
- `PeerLastPong` is renamed **`PeerSilence`**: seconds since the peer was last heard from. The old
  name remains as a deprecated alias for reading; construct `PeerSilence`.
- `PeerTimeout` defaults to **10 s** (was 5 s). It now measures the connection, so it only has to
  outlast a bad patch on a real link.
- The socket keeps at most `MAX_QUEUED_UNRELIABLE` (512) of each peer's unreliable packets waiting
  to be read, dropping the oldest. A tab that slept for minutes wakes to a bounded backlog.
  `dropped_backlog()` counts what was dropped.
- `RemoveLobbyParticipant` carries a `reason: SeatRemoval` (`Kicked`, `TimedOut`, `Left`). A host
  that times a client out inserts `SeatRemoval::TimedOut` on the seat before despawning it. The
  client leaves with the new **`LobbyLeftReason::TimedOut`** rather than `Kicked`.
- Round trips (`PeerRtt`, `PeerWireRtt`, `PeerReliableRtt`, `PeerRttJitter`) are measured exactly
  as before, through the frame loop and the network simulator. They are what a game's messages
  experience.
- `ParticipantLink` gains `wire_rtt`, the host's `PeerWireRtt` for that participant. That is the
  network's part of the round trip, and the figure to show as a ping: `rtt` also counts the wait for
  the participant's next frame. A `ParticipantLink` built by hand needs it.
- The loopback harness's `set_transport_keepalive(true)` makes a peer frozen by `step_only` keep
  being heard, as over WebRTC.

**What to change**
- Match `LobbyLeftReason::TimedOut` wherever you match `LobbyLeftReason`.
- Rename `PeerLastPong` to `PeerSilence`.
- Add `reason` to any `RemoveLobbyParticipant` you build.
- Both peers must be on protocol v3; the handshake refuses a v2 peer with "protocol version 3 here, 2
  there".

## Fix — the lobby entity is the session: ordered roster, lobby-scoped state

A client read `SyncLobbyParticipant` and `RemoveLobbyParticipant` in two unordered systems, so the
two arriving in one frame (a join then a drop, read after a hitch) were applied removal-first and
left a participant nothing would ever remove. A host could make the same ghost when a seat went in
the frame it was promoted. And state that belongs to one session was kept in resources that
outlived it: packets held by a join that died while still pending were replayed into the next join
to the same host.

- Roster changes and `LobbyClosed` are applied by one system, in the order they came off the wire.
  `ReceivedEnsembleMessage<SyncLobbyParticipant>` and friends are still written for anyone who
  reads them. A host only seats a participant if its seat still exists when the command runs.
- `HeldUntilVerified` is a **component** on the lobby entity (pending or promoted — `Lobby` and
  `PendingLobby` both require it), not a resource. So is the (internal) `ProtocolMatched`, and so
  is `PlayerDataPlugin`'s buffer of data waiting for its participant, which now also gives up after
  ten seconds. A packet or player data that arrives while the peer is in no lobby is dropped.
  Despawning the lobby is the reset, however the lobby ends.
- The components describing a client's link to its host are stripped on a change of host from one
  named list (`HostLinkState`, crate-internal), rather than a tuple written out at the one place.
- A peer's last `SetPlayerData<T>` is kept on its lobby and said again after a change of host: on
  promotion at once, otherwise once the new host is reached. An edit made while switching hosts
  was dropped and never re-sent.
- Inserts and removals on participants and seats that a same-frame removal may despawn use
  `try_insert` / `try_remove`, rather than panicking under Bevy's default error handler.

**What to change** Code that read `Res<HeldUntilVerified>` (tests, mostly) queries the component
instead: `Query<&HeldUntilVerified>`, one per lobby.

## Fix — a notice that arrives between sessions is not read in the next one

A peer in no lobby used to hold what an unverified sender said, and replay it once a later session
verified that sender. A player who pressed Leave, and whose seat the host then removed, received the
removal notice after it had left; when it joined again, the notice was replayed into the new
session, which ended as `Kicked`. A peer with no lobby now drops such packets, and removing a lobby
forgets everything held for it (see the section above: the held packets are on the lobby).

**What to change** Nothing.

## E5e — a Steam lobby outlives its host

The Steam backend turns E5c on. Every lobby it creates or enters is migratable, and Steam's lobby
owner is the arbiter. Nothing on the data channels changed.

### What the backend does

- Inserts `HostMigratable { successor_within: 60 s, reach_within: 20 s }` on `LobbyCreated` and
  on a successful `LobbyEnter`. Steam hands ownership over at once when an owner leaves. An owner
  that crashed is only dropped once Steam's servers notice, which takes tens of seconds.
- `LobbyHostSteamId` is no longer pinned for life. A new system, `follow_lobby_owner`, reads
  `lobby_owner()` every frame. When the owner is no longer the pinned host, this peer is promoted
  (it opens a seat for every member) or it repins the new owner. Either way it closes the session
  with the old host and triggers `NewHostNamed` with Steam's member list in the same frame.
- The pinned host leaving the Steam lobby triggers `HostLost` instead of a teardown. A failed P2P
  session with a host that is still in the lobby is left to the ping liveness check, which a pong
  can still undo. A pending join still fails at once.
- A host that Steam no longer names as owner was dropped from Steam and replaced. Its lobby ends
  with `LobbyLeft { SignallingLost }`, and no seat is told it was kicked.
- A member that leaves while there is no host to say so, or that a new host never reached, triggers
  `ParticipantDeparted`.
- A client restates its ready handshake while it reaches a new host, as it does while joining,
  because that handshake is what makes the new host seat it.
- `CloseLobby` also sets the `bevy_ensemble_closed` lobby data. A member that sees the host leave
  before `LobbyClosed` arrives checks that marker and leaves too, instead of taking over.

### Fixed: `LobbyLeft` once when a lobby ends two ways at once

A client's Steam teardown now despawns the lobby, and writes `LobbyLeft` or `LobbyJoinFailed`,
only if the lobby still exists when the command is applied. The core's `LobbyClosed` and Steam's
notice that the host left can no longer both report it. A lobby the core ends also closes the
session with its host.

**What to change** Everything in E5c's list now applies to a game on Steam. Stop treating an empty
`(Lobby, Without<Host>)` query as the end of the session. Read `HostChanged` and show
`AwaitingHost`. Use `CloseLobby` to end a game for everyone: `LeaveLobby` by a host hands the lobby
to whoever Steam picks. `examples/minimal_lobby.rs` shows all of these.

## E5d — a WebRTC lobby outlives its host

The WebRTC backend turns E5c on. Against a server with E5b, every lobby it creates or joins is
migratable; against an older server nothing changes. Nothing on the data channels changed, so the
wire hash is E5c's.

### What the backend does

- Declares `CAPABILITY_HOST_MIGRATION` right after `Authenticate`, on native and in the browser.
- On `LobbyMigratable`, inserts `HostMigratable` on the lobby: `successor_within` is the server's
  idle timeout plus the 20 s keep-alive interval plus 10 s (90 s against a default server, which is
  how long a host that froze without closing its socket takes to be replaced), and `reach_within` is
  the plugin's `join_timeout` plus 5 s (20 s by default).
- When the data channel to the host closes or fails on a joined, migratable lobby, triggers
  `HostLost` instead of despawning the lobby. A join still pending fails as before.
- On `HostChanged`, drops the old host's connection. The new host opens a connection to every
  remaining member and gives each a pending seat, as for a join. A follower drops any stale
  connection to the new host, points `LobbyHostUuid` at it and answers its offer. Both then trigger
  `NewHostNamed` with the server's member list.
- On `PlayerLeft` with no seat to despawn, triggers `ParticipantDeparted`, so a member who leaves
  mid-change is dropped from the roster.
- `CloseLobby` on a host also sends `ClientMessage::CloseLobby`, so the server ends the lobby for
  everyone even if the data-channel message is lost.

### Fixed: `LobbyLeft` twice when a lobby ends two ways at once

When the host's `LobbyClosed` and the server's `Disconnected` land on the same frame, the client now
hears `LobbyLeft` once. The WebRTC backend checks that the lobby still exists when its teardown is
applied, not when it reads the event, and the core no longer writes `LobbyLeft` for a lobby that is
already gone.

**What to change** Deploy the E5b server first. Then every item in E5c's list applies to a game on
this backend: read `HostChanged`, stop treating an empty `(Lobby, Without<Host>)` query as the end
of the session, show `AwaitingHost`, and use `CloseLobby` to end a game for everyone.
`examples/minimal_lobby.rs` shows all of these; Escape hands the lobby over and C closes it.
`tests/host_migration.rs` runs three apps against the in-process server over loopback WebRTC. It
needs the `server` feature.

## E5c — the lobby outlives its host, in the core

Nothing changes for a game until its backend marks a lobby `HostMigratable`; no shipped backend
does yet. The wire hash changes (`bevy_ensemble/LobbyClosed` is registered), so both peers must be
rebuilt, as for any registration.

### New: a lobby that waits for a new host

A backend inserts `HostMigratable { successor_within, reach_within }` on a lobby whose platform will
name a successor, triggers `HostLost` when its transport loses the host, and `NewHostNamed` when the
platform names one. The core does the rest: `AwaitingHost` on a client's lobby while it waits, a
promotion (`Host` inserted on the existing lobby entity, `HostUuid` changed, `AwaitingSeat` on the
participants not yet reconnected) or a follow (`HostUuid` changed, the protocol compared again before
anything from the new host is read), and `HostChanged { lobby, previous, new, promoted }` on every
peer. A host that stopped answering pings is waited for too, and taken back if it answers. See
`docs/lobbies.md` and `docs/backends.md`.

**What to change** Nothing to keep today's behaviour. To support a lobby that migrates:
- Read `HostChanged` where you now react to a lost session. `Added<Lobby>` does not fire again;
  `Added<Host>` marks a promotion. Query `With<Host>` each frame rather than deciding a role once.
- Keying "the session ended" on a `(Lobby, Without<Host>)` query going empty now fires on a client
  that is promoted: read `LobbyLeft`, or check for no lobby at all.
- `PeerRtt` and its siblings are removed from a lobby that changes host, and come back.
- `LeaveLobby` by a host of a migratable lobby hands it over. Write `CloseLobby` to end it for
  everyone.
- `HostGone` in a migratable lobby arrives only after `successor_within` has passed without a new
  host; show `AwaitingHost` meanwhile.

### New: `CloseLobby`

A host ends its lobby for everyone: clients are told (`LobbyClosed`, host-only) and end their session
with `LobbyLeft { HostGone }`, and the host writes `LeaveLobby` on the next frame. Ignored on a client.

### `VerifiedHost` next to `HandshakeVerified`

A client's lobby now records which host its protocol was compared with, and a packet is read only from
that host. A backend that inserted `HandshakeVerified` itself on a client lobby keeps working: with no
`VerifiedHost`, the marker counts for whoever `HostUuid` names, as before.

### Loopback

`set_host_migration`, `lose_host(HostDeparture::{Quits, Crashes, FallsSilent})`, `name_host`,
`migrate`, `try_host` and `members`; `LeaveLobby` is serviced by despawning the lobby. A client now sends
to the peer its own `HostUuid` names rather than to the network's host, and a host's seats are
remembered per host, so a replaced host that keeps running is routed as the host it thinks it is.
`host()` panics between `lose_host` and `name_host`.

## E5b — the signalling server can hand a lobby over

Nothing changes for any client yet: no released client declares the capability this adds, and
without it the server behaves exactly as before. Deploy the server before the clients that do.

### Appended to the protocol

`ClientMessage::DeclareCapabilities { capabilities }` (sent after `Authenticate`) and
`ClientMessage::CloseLobby`; `ServerMessage::LobbyMigratable { lobby_id, idle_timeout_secs }` and
`ServerMessage::HostChanged { lobby_id, previous_host, new_host, code, members }`;
`CAPABILITY_HOST_MIGRATION`. All appended, so every existing variant keeps its bytes
(`tests/protocol_compat.rs`).

### What the server does with them

A lobby whose host declared `CAPABILITY_HOST_MIGRATION` is migratable, and its creator and every
declaring joiner are sent `LobbyMigratable` after `LobbyCreated` / `LobbyJoined`. When its host
leaves — on request, or because the connection closed or went idle — the earliest-joined member
that declared the capability becomes the host under the same id and code, the listing shows its
name, and every remaining member is sent `HostChanged` with the members in join order. Members that
did not declare it get `Disconnected`, as they always did. `CloseLobby` from the host ends the
lobby for everyone without handing it over, migratable or not; from anyone else it is ignored.

Every message about a lobby's membership is now queued while the lobby is held, so a joiner racing
a host change always learns it joined, then that the lobby is migratable, then who the host became.

**What to change** In a custom client, nothing until you declare the capability; after that, handle
both new server messages. `LobbyJoined.existing_members` is now in join order.

## E5a — a host that leaves kicks nobody

Nothing on the wire changed. Groundwork for host migration: every fix here is to something that
already went wrong, and each would have ended a session that migration is meant to keep.

### A WebRTC host that leaves no longer kicks its clients

**Before** the WebRTC backend told a player it had been removed whenever its seat was removed,
including when the seat went with the host's own lobby. A host that left sent every client a
`RemoveLobbyParticipant` naming that client, and each ended its session as
`LobbyLeft { Kicked }` rather than `HostGone` — when the notice arrived before the connection
closed. The same happened when a host lost the signalling server. **After** the notice is sent
only while the seat's lobby is still hosted: a kick, a timeout, a refused protocol.
**What to change** Nothing. A game that treated `Kicked` from a host that was leaving as "the
host left" can drop that guess.

### Steam closes the sessions it opens, and leaves the lobby however the entity goes

**Before** packets went out through `ISteamNetworkingMessages`, and sessions were closed with
`close_p2p_session`, which belongs to the older `ISteamNetworking` and closed nothing. And a lobby
the core tore down — a kick, a ping timeout, a protocol mismatch — left this peer a member of the
Steam lobby. **After** sessions are closed through the messages interface, the backend leaves the
Steam lobby whenever a lobby entity goes, and a host leaving no longer despawns its seats ahead of
its lobby. **What to change** Nothing. The Steam example now leaves with `LeaveLobby`; a game that
copied its old teardown should do the same.

### An offer that arrives before its sender is known is held, not refused

**Before** lobby events and peer signals reach a WebRTC peer on separate channels. A host's offer
drained in the frame before `LobbyJoined` named its sender was refused, and an offer is sent once,
so the join waited out its timeout. **After** such an offer is held for up to two seconds — with
every later signal from that peer — and answered once its sender can be. **What to change**
Nothing.

### A socket reports nothing for a connection it has dropped

**Before** every connection reported its state on channels the `EnsembleSocket` shared. A
`Failed` still queued when a peer was disconnected was read as the first report of the next
connection to it, and since nothing is reported after `Failed`, that connection never reported
`Connected`. **After** each connection reports on its own channels, dropped with it.
**What to change** Nothing; `update_peers` and `update_routes` have the same signatures.

### CI runs the signalling tests

`tests/signalling.rs` needs the `server` feature, which `cargo test --workspace` does not enable,
so CI never ran it. It does now: `cargo test -p bevy_ensemble_webrtc --features server`.

## E4 — the first real join

Nothing on the wire changed. The first session between two processes over a real data
channel — `bevy_ticked`'s `netpeer` example, run by its multi-process test — never got past
the join, twice, for reasons the in-process harness could not produce. Both fixed here, with
loopback regression tests.

### A backend's ready handshake is decoded before the protocol is compared

**Before** every message from a peer whose protocol was not yet verified was held, the
protocol handshake excepted. The WebRTC backend promotes a pending lobby on its own ready
handshake, and the protocol handshake is announced on the promotion: held behind the
comparison it was meant to lead to, the ready handshake never arrived and no real join
completed. **After** `register_backend_handshake_message_type::<T>(name, authority)`
registers a backend's ready handshake as one decoded before verification; the WebRTC and
Steam backends use it. Every other control message still waits.
**What to change** A third-party backend registers its ready handshake with the new method
instead of `register_control_message_type`.

### A protocol match that arrives before its seat is kept

**Before** a client's protocol handshake that reached the host a frame before the host had
promoted it found no `LobbyClient` to mark and was dropped; it is sent once, so the join then
timed out. The same on a client whose lobby was still pending. **After** the match is
remembered (`ProtocolMatched`) and applied when the seat appears. No change for consumers.

## E3 — ICE restart and connection state

Nothing on the wire changed. A WebRTC session now survives a network path change — a phone
moving from Wi-Fi to cellular, a NAT rebinding a mapping — by restarting ICE and renegotiating
through the signalling server with the data channels kept. Before, ICE `disconnected` was logged
and hoped about, and `failed` ended the session.

### `PeerState` gained `Connecting` and `Reconnecting`

**Before** `PeerState` was `Connected | Disconnected | Failed`.
**After** `Connecting | Connected | Reconnecting | Disconnected | Failed`. `Connecting` is
reported once, first, for every peer. `Reconnecting` is reported from `Connected` when ICE loses
the path and is restarting; `Connected` follows when a new pair is nominated, `Failed` if none is
found within `ICE_RESTART_TIMEOUT` (15 s) or after `MAX_ICE_RESTARTS` (3) — both `pub const` in
`bevy_ensemble_sockets`. Nothing is reported after `Failed`.
**What to change** An exhaustive `match` on `PeerState` needs the two new arms. The right
reaction to `Reconnecting` is to do nothing: the channels are open, sends are queued by SCTP and
delivered when the path is back, and the socket will say `Connected` or `Failed`. Tearing down
on it turns a two-second blip into a lost session.
**Watch** `connected_peers()` now includes `Reconnecting` peers, since their channels are open.
Code that used it to mean "ICE has a pair right now" should track `update_peers` itself.

### `EnsembleSocket::restart_ice(peer)`

New. Restarts ICE on demand — for a "reconnect" button, or a test. Only the side that made the
original offer (the host, in the WebRTC backend) can restart, because a restart is an offer and
the other side's offers are refused; on the answerer it logs and does nothing, and the offerer's
ICE agent notices the same loss on its own. Counts against `MAX_ICE_RESTARTS`.

### What a game sees

On the host, a client whose path changes stays a `LobbyClient` throughout; on the client, the
lobby stands. `poll_socket_peers` logs `Reconnecting` at info and does nothing else. The only
new outcome is `Failed` *after* a session was up, when the restart finds no path in time: the
same teardown as `Disconnected` (`LobbyLeft { HostGone }` on the client, the `LobbyClient`
despawned on the host) plus a `LobbyJoinFailed` whose reason says the connection was lost rather
than never made.

`EnsembleSocket::discarded_candidates()` is new too: a count of remote ICE candidates the
transport refused, zero on a healthy socket, for soak tests to assert on. The native backend now
holds its own candidates until the offer or answer they belong to has been sent, so that a
restart's regathered candidates cannot arrive ahead of the offer that carries its credentials.

### `LivenessGrace`: the liveness check waits for the restart

New component in `bevy_ensemble`. `PeerTimeout` (default 5 s) would otherwise end the session a
restart was about to save: ICE takes a few seconds to notice a lost path and a restart a few
more. While a peer is `Reconnecting`, the WebRTC backend inserts
`LivenessGrace { extra: ICE_RESTART_TIMEOUT }` on that peer's entity (the `LobbyClient` on the
host, the lobby on a client) and removes it on `Connected`; `detect_dead_peers` adds `extra` to
the timeout while it is present. The grace adds, it does not replace: a peer that never comes
back is dropped after timeout plus grace, and a restart that fails reports `Failed` and tears
down on its own before that. A game or another backend with its own reason to expect silence
(a suspended tab it was told about) may insert it too.

## E2 — protocol v2: named types, a join handshake, framed datagrams, real latency

**This is a wire-format change.** Every peer of a session must be built from this commit or
later; the join handshake refuses anything else, and says which registration differs.

### Every message type is registered under a wire name

**Before**
```rust
app.register_ensemble_message_type::<ChatMessage>()
   .register_broadcast_message::<Wave>();
```
**After**
```rust
app.register_ensemble_message_type::<ChatMessage>("ChatMessage")
   .register_broadcast_message::<Wave>("Wave");
```
**Why** The index a type travels under is now its rank among the *sorted* wire names, not the
order plugins happened to register in. Two peers agree on every index exactly when they
registered the same names, and plugin order stops being a wire format. `wire_hash()` is the
number the handshake compares; `wire_names()` is the list. Renaming the Rust type is free;
renaming the wire name is a protocol change. Libraries use `"<crate>/<Type>"`.
**Delete** Golden tests that pin registration order; the `ProtocolEpoch` phantom component
bevy_kart registered to fold this registry's shape into another handshake; any comment saying
"plugin add order is part of the wire format".
**Watch** Registration after the first message has been encoded or decoded panics with the
latecomer's name. Register in `build`.

### The join handshake

The core sends a `ProtocolHandshake` (version, hash, sorted names) on every new `Lobby` and
`LobbyClient`. A match inserts `HandshakeVerified` on the client's lobby entity and on the host's
`LobbyClient`; anything that must not send to an unverified peer waits for it. A mismatch ends the
join on both sides: the client gets `LobbyLeft { reason: ProtocolMismatch(text) }` and
`LobbyJoinFailed`, the host despawns the `LobbyClient` and gets `LobbyJoinFailed`, and `text`
names the first differing registration. Backends' own ready handshakes are unchanged.

### One datagram per peer per channel per frame

Every message encoded during a frame is batched and flushed in `Last` as one
`SerializedLobbyPacket` per `(peer, channel)`, framed under a reserved type index. A single
message is not framed and costs what it did. `ReliableNoDelay` goes alone. Frames never exceed
`MAX_DATAGRAM_BYTES` (60 000); an unreliable frame past `UNRELIABLE_ADVISORY_BYTES` (1 200) is
logged once. `NetMetrics` gained `tx_messages`, `rx_messages` and `largest_unreliable_packet`;
`tx_packets`/`rx_packets` now count datagrams.
**Watch** A backend observing `SerializedLobbyPacket` sees it at the end of the frame, not at
the trigger. A packet addressed to an entity despawned earlier in the frame (the kick
notification) no longer resolves on backends that look the entity up; the loopback backend
remembers recent clients and still delivers it.

### `received_at` is an `Instant`

`ReceivedEnsembleMessage::received_at` is `bevy_ensemble::Instant` (a `web_time::Instant`, so it
works on wasm), stamped by the backend on its receiving task — not `Time::elapsed()` at decode.
`decode_ensemble_packet` takes it as a fourth argument. Peer dwell is now the time an app really
held a ping, and `PeerWireRtt` is no longer identical to `PeerRtt`. Backends that construct
`ReceivedEnsembleMessage` themselves pass `Instant::now()`.

### Pings on both channels

`EnsemblePing`/`EnsemblePong` carry `reliable: bool`; one of each goes out per interval. The new
`PeerReliableRtt` is the round trip on the reliable, ordered channel — retransmits and
head-of-line blocking included — which is what a lockstep buffer has to cover. `PeerRtt`,
`PeerWireRtt` and `PeerRttJitter` keep their meaning (unreliable channel).

### What to delete in consumers

| Consumer | Delete | Use instead |
|---|---|---|
| bevy_kart `src/main.rs`, `src/wire_format.rs` | `ProtocolEpoch`, "plugin add order is the wire format" | `wire_hash()`, the handshake |
| squiggles `tests/wire_format.rs` | pinning every index | `wire_names()` |
| bevy_ticked lockstep adaptive buffer | sizing from `PeerRtt` | `PeerReliableRtt` |

## E1 — the trust boundary, liveness, and no placeholder identity

Nothing on the wire changed shape. What changed is who is believed.

### The transport sender is the only sender

**Before** a broadcast envelope's `sender` field was believed as written, so a client could put the
host's uuid in it; `SyncPlayerData { player_uuid }` was applied to whatever player it named; a
client applied `SyncLobbyParticipant` and `RemoveLobbyParticipant` from any peer.
**After** the host overwrites the envelope's sender with the transport's; player data is accepted
on the host only for the sender's own uuid; and every message type carries a
[`MessageAuthority`]: `Any` (the default) or `HostOnly`, which a client accepts only from the peer
named by the new `HostUuid` resource. Refusals are counted in `RefusedPackets` and logged three
times, then at debug level.
**What to change** Nothing for `Any` types. Register anything a client must take only from its
host with `register_ensemble_message_type_with::<T>(MessageAuthority::HostOnly)`. Protocol-level
types that must never travel inside a broadcast envelope (handshakes, pings) use
`register_control_message_type`. Game-side sender checks that compared `message.sender` to the
host are now redundant and can go.
**Watch** `HostUuid` must be present on a client before host-only traffic arrives. Every shipped
backend sets it as part of joining; a custom backend has to. A client that has not been told who
its host is trusts nobody with an authoritative message.

### Pings carry a sequence number, not a timestamp

`EnsemblePing { seq }` / `EnsemblePong { seq, dwell_micros }`. A pong that answers no ping this peer
sent is ignored; a claimed dwell is clamped into the round trip; a round trip over 30 s is not a
sample. `PeerRtt`, `PeerWireRtt`, `PeerRttJitter` keep their meaning. Nothing to change unless you
constructed these types yourself.

### Dead peers are noticed

`PeerTimeout(Option<Duration>)`, default 5 s, inserted by `EnsemblePlugin`. A client that has not
answered in that long is despawned on the host as if it had disconnected; a host that has not
answered ends the client's session with `LobbyLeft { reason: PeerTimeout }`. `PeerLastPong` now
exists from the moment a peer is known, not from its first pong. Override the resource to change
the limit or set `PeerTimeout(None)` to disable.

### `LobbyLeft` says why a session ended

A new message, `LobbyLeft { reason: LobbyLeftReason }`, with reasons `Left`, `Kicked`, `HostGone`,
`PeerTimeout`, `SignallingLost`, `ProtocolMismatch(String)`. Read it instead of
`RemovedComponents<Lobby>`, which never fires for a join that was refused and cannot tell a kick
from a crash.

### There is no placeholder identity

**Before** `StartHosting` inserted `LocalMultiplayerPlayerId(LOCAL_PLAYER_UUID)` (zero) until the
backend replaced it, and a host once adopted its role under it.
**After** the resource is absent until the backend knows the identity. `LOCAL_PLAYER_UUID` is
gone. `add_host_lobby_participant` no longer depends on `Added<Lobby>`, so a participant is
created whenever the identity arrives. A broadcast sent while the identity is unknown is dropped
with a warning rather than sent as player zero.
**What to change** Anything that read `LocalMultiplayerPlayerId` unconditionally: take it as
`Option<Res<_>>`. Anything that compared against `LOCAL_PLAYER_UUID` to mean "not yet known":
compare against absence. Games with a solo mode that reused the constant pick their own.

### Backends

- `bevy_ensemble_sockets` native: one writer task per peer, so same-frame reliable sends arrive
  in order (they did not; a consumer measured 14–75% reordering). `disconnect_peer` closes the
  peer connection (its tasks and sockets used to leak). WASM negotiation errors are warnings, not
  panics.
- `bevy_ensemble_webrtc`: a client keeps the host's uuid from `LobbyJoined`, sends only to it,
  accepts offers and the ready handshake only from it, and drops packets from anyone else. Another
  peer's disconnect no longer tears the client's lobby down. A signalling keep-alive is sent every
  20 s. The signalling server hands out random lobby ids, requires authentication before
  `ListLobbies`, rate-limits, closes idle connections, clamps `max_players`, and relays signals
  only between a lobby's host and a member.
- `bevy_ensemble_steam`: P2P session requests are accepted only from lobby members; packets are
  decoded only from members (host) or the lobby owner (client).

### What to delete in consumers

| Consumer | Delete | Use instead |
|---|---|---|
| squiggles | client-side "is this from the host" checks (§15) | `MessageAuthority::HostOnly` |
| squiggles, bevy_factory, run-2d | `RemovedComponents<Lobby>`-based teardown and stuck-join timers | `LobbyLeft` |
| bevy_factory `game/multiplayer.rs` | `LocalPlayerIdentity` + `sync_local_player_identity` placeholder handling | `Option<Res<LocalMultiplayerPlayerId>>` |
| una_zombies | `SOLO_PLAYER_UUID = LOCAL_PLAYER_UUID` | a constant of its own |
| squiggles | `docs/upstream-patches/0001-sockets-one-sender-task-per-peer.patch` | landed |

## E0 — loopback harness additions

The `bevy_ensemble_loopback` backend grew the things every consumer had written around it.
Nothing in the message path changed; two API edges did.

### `Link` gained fields — use the builders

**Before**
```rust
Session::new(2).with_link(Link { delay: ms(60), jitter: ms(120), loss: 0.15 })
```
**After**
```rust
Session::new(2).with_link(Link::perfect().with_delay(ms(60)).with_jitter(ms(120)).with_loss(0.15))
// or: Link { delay: ms(60), jitter: ms(120), loss: 0.15, ..Link::perfect() }
```
**Why** `Link` now also carries `duplicate`, `reorder` and `max_message_size`, all of which apply
to unreliable packets only. A struct literal that names three fields no longer compiles.
`Link::bad_wifi()` now duplicates 1% of unreliable packets, mirroring `NetPreset::BadWifi`.

### `set_link` clears per-direction overrides

`set_link(link)` sets the default for every direction *and* forgets any
`set_link_between`/`set_link_pair` override. Call it first, then override.

### New, no change needed

- Per-direction links: `set_link_between(from, to, link)`, `set_link_pair(a, b, a_to_b, b_to_a)`,
  `link_between(from, to)`. `PeerRtt` published to each client now reflects its own two links.
- Lifecycle the real backends have: `add_pending_client` + `promote`, `set_local_id(peer, Option)`,
  `leave` / `rejoin`, `rehost(new_host)`, `half_open` / `reconnect`. `is_connected` now answers
  `false` for pending, half-open, disconnected and departed peers; `is_pending`, `is_half_open`,
  `has_left` and `try_lobby` are the finer questions.
- Stepping: `update_peer`, `step_only(&[peers])` (everyone else is frozen), `step_with(closure)`.
- Observation and faults: `trace_packets(true)`, `trace()` / `take_trace()` of `SentPacket { frame,
  from, to, mode, bytes, fate }`, `bytes_sent` / `packets_sent` counters (always on), `drop_next`,
  `corrupt_next`, `deliver_raw`.
- `seed(u64)` and `rng()` (a `SeededRng`) for reproducible test content. Consumers that carried
  their own `Lcg` can delete it.
- `EnsembleMessageRegistry::index_of::<T>()` is public. A test that pinned indices by encoding a
  value of each type and reading the two-byte prefix back can ask the registry instead.

### What to delete in consumers

| Consumer | Delete | Use instead |
|---|---|---|
| squiggles `src/testing/mod.rs` | `leave`, `rejoin`, `rehost`, `add_client_with_key` scaffolding; `trace_packets`/`SentPacket`; `Lcg` | the same names on `LoopbackNetwork`; `SeededRng` |
| squiggles `tests/wire_format.rs` | `index_of` that decodes the wire | `EnsembleMessageRegistry::index_of` |
| bevy_factory `src/testing/harness.rs` | `step_frame_with_ticks` plumbing over `advance`/`update_all` | still needs the game's tick driver; `step_with` gives the per-peer hook |
| run-2d `src/net_tests.rs` | the freeze-a-peer loop (`advance(1)` + `host.update()` + `collect_outbound()`) | `step_only(&[host])` |
