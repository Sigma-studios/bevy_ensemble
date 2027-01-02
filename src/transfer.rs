//! Sending something large — a map, a picture — without choking the game: [`TransferPlugin`].
//!
//! A message over [`MAX_DATAGRAM_BYTES`](crate::MAX_DATAGRAM_BYTES) does not travel, and many
//! smaller ones sent at once fill the reliable channel, where everything else reliable then waits
//! behind them. A transfer goes in parts, with only a window of them on their way at any time; the
//! receiver says what it has, which moves the window on and is the progress both sides can show.

use std::sync::Arc;

use bevy::{ecs::system::SystemParam, prelude::*};
use serde::{Deserialize, Serialize};

use crate::{
    AwaitingHost, EnsembleAppExt, EnsembleSet, Host, HostUuid, Lobby, LobbyClient,
    LobbyClientMessage, LobbyClientPlayerUuid, LobbyMessage, MessageAuthority, PlayerUUID,
    ReceivedEnsembleMessage,
};

/// The bytes in one part: what every browser carries as one message.
const PART_BYTES: usize = 16 * 1024;
/// The longest [`SendTransfer::name`] taken, in bytes.
const MAX_NAME_BYTES: usize = 256;

/// Lets peers send each other large things in parts.
///
/// Trigger [`SendTransfer`] where you would trigger a [`LobbyMessage`] or a [`LobbyClientMessage`];
/// it ends in a [`TransferReceived`] on the other side and a [`TransferSent`] on this one, or in a
/// [`TransferFailed`]. [`Transfers`] has the progress of both.
///
/// ```rust,ignore
/// app.add_plugins(TransferPlugin { max_bytes: 256 * 1024, ..default() });
///
/// fn send_the_map(client: Entity, map: &Map, mut commands: Commands) {
///     commands.entity(client)
///         .trigger(|entity| SendTransfer::new(entity, &map.name, map.bytes.clone()));
/// }
/// ```
///
/// Anybody in the lobby can send the host anything up to `max_bytes`: check who sent it, its name,
/// and the bytes themselves. Every peer must have the plugin: it registers a message, which the
/// join handshake compares.
pub struct TransferPlugin {
    /// The largest thing this peer sends, or takes from another. 1 MiB by default.
    pub max_bytes: usize,
    /// The most on its way to one player at a time. 32 KiB by default: about 400 KB/s at a 50 ms
    /// round trip, while a host sending to a full lobby still has room for its game. Keep it well
    /// under the 256 KB a peer holds for a player who is still joining.
    pub window_bytes: usize,
}

impl Default for TransferPlugin {
    fn default() -> Self {
        Self {
            max_bytes: 1024 * 1024,
            window_bytes: 32 * 1024,
        }
    }
}

impl Plugin for TransferPlugin {
    fn build(&self, app: &mut App) {
        app.register_control_message_type::<TransferWord>(
            "bevy_ensemble/Transfer",
            MessageAuthority::HostOnly,
        )
        .add_message::<TransferReceived>()
        .add_message::<TransferSent>()
        .add_message::<TransferFailed>()
        .insert_resource(Transfers {
            max_bytes: self.max_bytes,
            window_bytes: self.window_bytes.max(1),
            outgoing: Vec::new(),
            incoming: Vec::new(),
            next_id: 0,
        })
        .add_observer(queue_transfer)
        .add_systems(PreUpdate, receive.after(EnsembleSet::ReceivePackets))
        .add_systems(PostUpdate, send);
    }
}

/// Send `bytes` in parts. Triggered on a [`LobbyClient`], to that player; on the lobby, to the host,
/// or from the host to everybody in it. One goes to each player at a time, the rest wait their turn.
#[derive(EntityEvent, Clone, Debug)]
pub struct SendTransfer {
    pub entity: Entity,
    /// What it is, for the receiver; up to 256 bytes.
    pub name: String,
    pub bytes: Arc<[u8]>,
}

impl SendTransfer {
    pub fn new(entity: Entity, name: impl Into<String>, bytes: impl Into<Arc<[u8]>>) -> Self {
        Self {
            entity,
            name: name.into(),
            bytes: bytes.into(),
        }
    }
}

/// Something arrived whole.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct TransferReceived {
    /// The player who sent it, as the transport knows them.
    pub peer: PlayerUUID,
    pub name: String,
    pub bytes: Vec<u8>,
}

/// `peer` has everything this peer sent it under `name`.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct TransferSent {
    pub peer: PlayerUUID,
    pub name: String,
}

/// A transfer ended before it was whole. Nothing of it is kept; send it again to try again.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct TransferFailed {
    pub peer: PlayerUUID,
    pub name: String,
    /// Whether this peer was sending it, rather than receiving it.
    pub sending: bool,
    pub reason: TransferFailure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferFailure {
    /// Over this peer's [`TransferPlugin::max_bytes`], or the other's.
    TooLarge,
    /// The other peer [cancelled](Transfers::cancel) it.
    Cancelled,
    /// The player left, the link broke, or the lobby changed host.
    LinkLost,
}

/// The transfers under way, both ways.
#[derive(Resource)]
pub struct Transfers {
    max_bytes: usize,
    window_bytes: usize,
    outgoing: Vec<Outgoing>,
    incoming: Vec<Incoming>,
    next_id: u32,
}

/// How far one transfer has come. See [`Transfers::iter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferProgress<'a> {
    pub peer: PlayerUUID,
    pub name: &'a str,
    /// Whether this peer is sending it, rather than receiving it.
    pub sending: bool,
    /// Bytes the receiver has.
    pub done: usize,
    pub total: usize,
}

impl Transfers {
    /// Everything being sent, or waiting to be, then everything being received.
    pub fn iter(&self) -> impl Iterator<Item = TransferProgress<'_>> {
        let sending = self.outgoing.iter().map(|out| TransferProgress {
            peer: out.peer,
            name: &out.name,
            sending: true,
            done: out.acked,
            total: out.bytes.len(),
        });
        let receiving = self.incoming.iter().map(|coming| TransferProgress {
            peer: coming.peer,
            name: &coming.name,
            sending: false,
            done: coming.bytes.len(),
            total: coming.total,
        });
        sending.chain(receiving)
    }

    /// Stop every transfer of `name` with `peer`, whichever way it goes. The other side reads a
    /// [`TransferFailed`]; this one does not.
    pub fn cancel(&mut self, peer: PlayerUUID, name: &str) {
        for out in &mut self.outgoing {
            out.cancelled |= out.peer == peer && out.name == name;
        }
        for coming in &mut self.incoming {
            coming.cancelled |= coming.peer == peer && coming.name == name;
        }
    }
}

struct Outgoing {
    id: u32,
    peer: PlayerUUID,
    /// What it is sent through: the player's [`LobbyClient`] on the host, the lobby on a client.
    link: Entity,
    name: String,
    bytes: Arc<[u8]>,
    started: bool,
    sent: usize,
    acked: usize,
    cancelled: bool,
}

struct Incoming {
    id: u32,
    peer: PlayerUUID,
    link: Entity,
    name: String,
    total: usize,
    bytes: Vec<u8>,
    cancelled: bool,
}

/// `id` is the sender's. The reliable channel is ordered, so a part needs no offset.
#[derive(Message, Clone, Debug, Serialize, Deserialize)]
enum TransferWord {
    Start {
        id: u32,
        name: String,
        total: u64,
    },
    Part {
        id: u32,
        bytes: Vec<u8>,
    },
    /// From the receiver: all it has.
    Got {
        id: u32,
        bytes: u64,
    },
    /// From either: no more of this one.
    Stop {
        id: u32,
        by_sender: bool,
        reason: TransferFailure,
    },
}

/// Who this peer can send to, and through which entity.
#[derive(SystemParam)]
struct Links<'w, 's> {
    lobbies: Query<'w, 's, (Entity, Has<Host>), (With<Lobby>, Without<AwaitingHost>)>,
    clients: Query<'w, 's, (Entity, &'static LobbyClientPlayerUuid), With<LobbyClient>>,
    host: Option<Res<'w, HostUuid>>,
}

impl Links<'_, '_> {
    /// What `peer` is reached through now.
    fn to(&self, peer: PlayerUUID) -> Option<Entity> {
        let (lobby, hosting) = self.lobbies.single().ok()?;
        if hosting {
            let mut clients = self.clients.iter();
            clients.find(|(_, uuid)| uuid.0 == peer).map(|(e, _)| e)
        } else {
            let host = self.host.as_deref()?;
            (host.0 == peer).then_some(lobby)
        }
    }

    /// Everybody something triggered on `entity` goes to.
    fn through(&self, entity: Entity) -> Vec<(Entity, PlayerUUID)> {
        let clients = self.clients.iter().map(|(client, uuid)| (client, uuid.0));
        match self.lobbies.get(entity) {
            Ok((_, true)) => clients.collect(),
            Ok((lobby, false)) => self.host.iter().map(|host| (lobby, host.0)).collect(),
            Err(_) => clients.filter(|(client, _)| *client == entity).collect(),
        }
    }

    fn say(&self, commands: &mut Commands, link: Entity, word: TransferWord) {
        let Ok(mut link_commands) = commands.get_entity(link) else {
            return;
        };
        if self.clients.contains(link) {
            link_commands.trigger(|entity| LobbyClientMessage::new(entity, word));
        } else {
            link_commands.trigger(|entity| LobbyMessage::new(entity, word));
        }
    }
}

fn queue_transfer(
    asked: On<SendTransfer>,
    links: Links,
    mut transfers: ResMut<Transfers>,
    mut failed: MessageWriter<TransferFailed>,
) {
    let to = links.through(asked.entity);
    if to.is_empty() {
        debug!("nobody to send `{}` to", asked.name);
    }
    for (link, peer) in to {
        if asked.bytes.len() > transfers.max_bytes || asked.name.len() > MAX_NAME_BYTES {
            failed.write(TransferFailed {
                peer,
                name: asked.name.clone(),
                sending: true,
                reason: TransferFailure::TooLarge,
            });
            continue;
        }
        transfers.next_id = transfers.next_id.wrapping_add(1);
        let id = transfers.next_id;
        transfers.outgoing.push(Outgoing {
            id,
            peer,
            link,
            name: asked.name.clone(),
            bytes: asked.bytes.clone(),
            started: false,
            sent: 0,
            acked: 0,
            cancelled: false,
        });
    }
}

/// End what was cancelled, or has lost its link, then send each player what its window has room for.
fn send(
    mut commands: Commands,
    links: Links,
    mut transfers: ResMut<Transfers>,
    mut failed: MessageWriter<TransferFailed>,
) {
    if transfers.outgoing.is_empty() && transfers.incoming.is_empty() {
        return;
    }
    let window = transfers.window_bytes;
    let stop = |id, by_sender| TransferWord::Stop {
        id,
        by_sender,
        reason: TransferFailure::Cancelled,
    };
    transfers.outgoing.retain(|out| {
        if links.to(out.peer) != Some(out.link) {
            failed.write(out.failed(TransferFailure::LinkLost));
            return false;
        }
        if out.cancelled && out.started {
            links.say(&mut commands, out.link, stop(out.id, true));
        }
        !out.cancelled
    });
    transfers.incoming.retain(|coming| {
        if links.to(coming.peer) != Some(coming.link) {
            failed.write(coming.failed(TransferFailure::LinkLost));
            return false;
        }
        if coming.cancelled {
            links.say(&mut commands, coming.link, stop(coming.id, false));
        }
        !coming.cancelled
    });

    let mut busy: Vec<PlayerUUID> = Vec::new();
    for out in &mut transfers.outgoing {
        if busy.contains(&out.peer) {
            continue;
        }
        busy.push(out.peer);
        if !out.started {
            out.started = true;
            let start = TransferWord::Start {
                id: out.id,
                name: out.name.clone(),
                total: out.bytes.len() as u64,
            };
            links.say(&mut commands, out.link, start);
        }
        while out.sent < out.bytes.len() && out.sent - out.acked < window {
            let end = (out.sent + PART_BYTES.min(window)).min(out.bytes.len());
            let part = TransferWord::Part {
                id: out.id,
                bytes: out.bytes[out.sent..end].to_vec(),
            };
            links.say(&mut commands, out.link, part);
            out.sent = end;
        }
    }
}

impl Outgoing {
    fn failed(&self, reason: TransferFailure) -> TransferFailed {
        TransferFailed {
            peer: self.peer,
            name: self.name.clone(),
            sending: true,
            reason,
        }
    }
}

impl Incoming {
    fn failed(&self, reason: TransferFailure) -> TransferFailed {
        TransferFailed {
            peer: self.peer,
            name: self.name.clone(),
            sending: false,
            reason,
        }
    }
}

fn receive(
    mut commands: Commands,
    links: Links,
    mut words: MessageReader<ReceivedEnsembleMessage<TransferWord>>,
    mut transfers: ResMut<Transfers>,
    mut received: MessageWriter<TransferReceived>,
    mut sent: MessageWriter<TransferSent>,
    mut failed: MessageWriter<TransferFailed>,
) {
    for word in words.read() {
        let Some(peer) = word.sender else { continue };
        let Some(link) = links.to(peer) else { continue };
        let (outgoing, coming) = {
            let Transfers {
                outgoing, incoming, ..
            } = &*transfers;
            let (TransferWord::Start { id, .. }
            | TransferWord::Part { id, .. }
            | TransferWord::Got { id, .. }
            | TransferWord::Stop { id, .. }) = &word.message;
            (
                outgoing.iter().position(|t| t.peer == peer && t.id == *id),
                incoming.iter().position(|t| t.peer == peer && t.id == *id),
            )
        };
        let refuse = |commands: &mut Commands, id, reason| {
            let stop = TransferWord::Stop {
                id,
                by_sender: false,
                reason,
            };
            links.say(commands, link, stop);
        };
        match &word.message {
            TransferWord::Start { id, name, total } => {
                // One at a time from each player, which is also what bounds what they can make
                // this peer hold.
                transfers.incoming.retain(|coming| {
                    if coming.peer == peer {
                        failed.write(coming.failed(TransferFailure::Cancelled));
                    }
                    coming.peer != peer
                });
                if *total > transfers.max_bytes as u64 || name.len() > MAX_NAME_BYTES {
                    warn!("refusing {total} bytes from {peer:#x}: too large");
                    refuse(&mut commands, *id, TransferFailure::TooLarge);
                    continue;
                }
                transfers.incoming.push(Incoming {
                    id: *id,
                    peer,
                    link,
                    name: name.clone(),
                    total: *total as usize,
                    bytes: Vec::new(),
                    cancelled: false,
                });
                if *total > 0 {
                    continue;
                }
            }
            TransferWord::Part { bytes, id } => {
                // None of it if it was refused or cancelled: what was on its way still arrives.
                let Some(index) = coming else { continue };
                let coming = &mut transfers.incoming[index];
                if coming.bytes.len() + bytes.len() > coming.total {
                    warn!("{peer:#x} sent more of `{}` than it said", coming.name);
                    failed.write(coming.failed(TransferFailure::TooLarge));
                    transfers.incoming.remove(index);
                    refuse(&mut commands, *id, TransferFailure::TooLarge);
                    continue;
                }
                coming.bytes.extend_from_slice(bytes);
            }
            TransferWord::Got { bytes, .. } => {
                let Some(index) = outgoing else { continue };
                let out = &mut transfers.outgoing[index];
                out.acked = out.acked.max((*bytes as usize).min(out.sent));
                if out.started && out.acked == out.bytes.len() {
                    let out = transfers.outgoing.remove(index);
                    sent.write(TransferSent {
                        peer,
                        name: out.name,
                    });
                }
                continue;
            }
            TransferWord::Stop {
                by_sender, reason, ..
            } => {
                let ended = if *by_sender {
                    coming.map(|index| transfers.incoming.remove(index).failed(*reason))
                } else {
                    outgoing.map(|index| transfers.outgoing.remove(index).failed(*reason))
                };
                if let Some(ended) = ended {
                    failed.write(ended);
                }
                continue;
            }
        }
        // Something more of one that is arriving.
        let Some(index) = transfers.incoming.iter().position(|t| t.peer == peer) else {
            continue;
        };
        let coming = &transfers.incoming[index];
        let got = TransferWord::Got {
            id: coming.id,
            bytes: coming.bytes.len() as u64,
        };
        links.say(&mut commands, link, got);
        if coming.bytes.len() == coming.total {
            let coming = transfers.incoming.remove(index);
            received.write(TransferReceived {
                peer,
                name: coming.name,
                bytes: coming.bytes,
            });
        }
    }
}
