# Messaging

`bevy_ensemble` provides a type-safe message system for sending custom data over the network. Messages are serialized with postcard, indexed by wire name for a compact wire format, and delivered through Bevy's message system.

## Defining a Message

Any type that implements `Message`, `Serialize`, `Deserialize`, and `Clone` automatically satisfies the `EnsembleMessage` trait:

```rust,ignore
#[derive(Message, Clone, Debug, serde::Serialize, serde::Deserialize)]
struct ChatMessage {
    sender_name: String,
    text: String,
}
```

## Registering Messages

Every message type is registered during app setup under a wire name. The wire index is the
name's rank among all registered names, frozen when the app finishes building, so
registration order does not matter and two peers with the same set of names agree on every
index. A name registered twice, or a registration after the app is built, panics. The join
handshake (E2) compares `wire_hash()` — the hash of the sorted names — and refuses a peer
whose set differs, naming the first difference.

```rust,ignore
app.register_ensemble_message_type::<ChatMessage>("chat")
    .register_ensemble_message_type::<PlayerAction>("player_action")
    .register_ensemble_message_type_with::<GameState>("game_state", MessageAuthority::HostOnly);
```

`MessageAuthority::HostOnly` makes a type one that only the host may send: a client that
receives it from anyone else drops it, and the host never relays it. "The host" is whoever
`HostUuid` names at the time, which changes when a lobby migrates to a new host.

## Sending Messages

Trigger a `LobbyMessage<T>` on a lobby entity to send a message:

```rust,ignore
fn send_chat(mut commands: Commands, lobby: Single<Entity, With<Lobby>>) {
    let message = ChatMessage {
        sender_name: "Alice".into(),
        text: "Hello everyone!".into(),
    };
    commands.entity(*lobby).trigger(move |entity| LobbyMessage {
        entity,
        message,
    });
}
```

### Routing Rules

- **From a host lobby**: The message is forwarded to **all** connected `LobbyClient` entities.
- **From a client lobby**: The message is sent **to the host only**.

There is no direct client-to-client messaging. All messages flow through the host.

## Receiving Messages

Read incoming messages with a `MessageReader`:

```rust,ignore
fn receive_chat(mut messages: MessageReader<ReceivedEnsembleMessage<ChatMessage>>) {
    for msg in messages.read() {
        println!("[{:?}] {}: {}", msg.sender, msg.message.sender_name, msg.message.text);
    }
}
```

The `sender` field contains the `PlayerUUID` of the remote player, or `None` if unknown.

## The Host Relay Pattern

Since clients can only send to the host, a common pattern is:

1. Client sends an **intent** message to the host.
2. Host validates and processes the intent.
3. Host broadcasts a **result** message to all clients (including itself, if desired).

```rust,ignore
// Intent: client tells the host what they want to do
#[derive(Message, Clone, Debug, serde::Serialize, serde::Deserialize)]
struct MoveIntent {
    direction: Vec2,
}

// Result: host tells everyone what actually happened
#[derive(Message, Clone, Debug, serde::Serialize, serde::Deserialize)]
struct PlayerMoved {
    player_uuid: PlayerUUID,
    new_position: Vec3,
}

// On the host: validate and relay
fn handle_move_intents(
    mut commands: Commands,
    mut messages: MessageReader<ReceivedEnsembleMessage<MoveIntent>>,
    lobby: Single<Entity, (With<Lobby>, With<Host>)>,
) {
    for msg in messages.read() {
        let Some(sender) = msg.sender else { continue };

        // Validate, compute new position, etc.
        let new_position = Vec3::new(msg.message.direction.x, 0.0, msg.message.direction.y);

        // Broadcast the result to all clients
        let result = PlayerMoved { player_uuid: sender, new_position };
        commands.entity(*lobby).trigger(move |entity| LobbyMessage {
            entity,
            message: result,
        });
    }
}
```

## Relaying to Some

Team chat, callouts and voice must only leave the host for those who may hear them.
`register_relayed_message` has the host ask the game, for each message, and hold every sender to a
rate:

```rust,ignore
app.register_relayed_message::<TeamChat, _>("team_chat", RelayLimit::new(2.0, 6.0), to_the_team);

// Runs on the host, for every message, its own included. `to` starts as every player.
fn to_the_team(InMut(said): InMut<Relaying<TeamChat>>, teams: Query<(&PlayerOwned, &Team)>) {
    let team = |who| teams.iter().find(|(owner, _)| owner.0 == who).map(|(_, team)| *team);
    let speaker = team(said.from);
    said.to.retain(|who| team(*who) == speaker);
    said.message.text.truncate(120); // what the filter changes, everybody hears changed
}

// Any peer.
commands.entity(lobby).trigger(|e| RelayMessage::new(e, TeamChat { text })); // or new_unreliable

// Everybody it reaches, the host and the speaker included if the filter left them in.
fn show(mut heard: MessageReader<ReceivedEnsembleMessage<TeamChat>>) { /* `sender` said it */ }
```

Clear `to` to refuse a message. With no lobby (a player alone) there is nobody to relay to.

## Values the Host Owns

For what the host decides and everybody reads — the lobby's settings, the map that was picked — there
is no message to write. `HostOwnedPlugin<T>` keeps the resource `T` the host's on every peer:

```rust,ignore
app.add_plugins(HostOwnedPlugin::<LobbySettings>::default());

// On the host. Everybody else just reads `Res<LobbySettings>`.
fn set_rounds(mut settings: ResMut<LobbySettings>) {
    settings.rounds = 5;
}
```

It is sent when it changes and to each player who joins. A new host keeps the value and says it from
then on. A client has it on loan: out of the lobby, its resource is put back to what it was before.

## Sending Something Large

A message over 60 000 bytes does not travel, and many smaller ones sent at once hold up everything
else on the reliable channel. `TransferPlugin` sends in parts, with a window of them on their way at a
time:

```rust,ignore
app.add_plugins(TransferPlugin { max_bytes: 256 * 1024, ..default() });

// On a `LobbyClient`, to that player; on the lobby, to the host, or from the host to everybody.
commands.entity(client).trigger(|e| SendTransfer::new(e, "map:arena", bytes));

fn take(mut received: MessageReader<TransferReceived>) { /* peer, name, bytes */ }

fn show(transfers: Res<Transfers>) {
    for t in transfers.iter() {
        println!("{} {}%", t.name, 100 * t.done / t.total.max(1));
    }
}
```

- The sender reads `TransferSent` once the other side has it all. Either side reads `TransferFailed`
  when it is too large for one of them, the other cancelled it (`Transfers::cancel`), or the link
  went: the player left, or the lobby changed host. Nothing is resumed; send it again.
- One goes to each player at a time, and the rest wait their turn.
- `window_bytes` (32 KiB) is the most on its way to one player. Larger is faster on a long link, and
  holds up the game's own reliable messages for longer.
- Anybody in the lobby can send the host anything up to `max_bytes`. Check who sent it and what it is.

## Message Encoding Pipeline

Understanding the internal pipeline can help with debugging:

```text
LobbyMessage<T>              (triggered by your code on a lobby entity)
       │
       ▼
LobbyClientMessage<T>        (routed to individual client entities)
       │
       ▼
SerializedLobbyPacket         (postcard-encoded bytes, framed per peer and channel, ready for transport)
       │
       ▼
Platform Backend              (sends bytes over the network)
```

On the receiving side:

```text
Platform Backend              (receives bytes from network)
       │
       ▼
decode_ensemble_packet()      (deserializes and dispatches)
       │
       ▼
ReceivedEnsembleMessage<T>    (read by your systems via MessageReader)
```

## Wire Format

Each packet is:
- **2 bytes**: Little-endian `u16` type index (the wire name's rank among the sorted names)
- **N bytes**: postcard-encoded message payload

This keeps packets compact while supporting arbitrary custom types.
