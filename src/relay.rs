//! What one player says and the host passes on to those who may hear it: [`RelayAppExt`].
//!
//! [`BroadcastLobbyMessage`](crate::BroadcastLobbyMessage) reaches everybody. Team chat, callouts
//! and voice must not: a message that should not be heard must never leave the host, or anybody
//! reading their own memory has it. So the host asks the game who may hear each message, and holds
//! every sender to a rate.

use std::time::Duration;

use bevy::{
    ecs::system::{IntoSystem, SystemId},
    platform::collections::HashMap,
    prelude::*,
};
use serde::{Deserialize, Serialize};

use crate::{
    EnsembleAppExt, EnsembleMessage, EnsembleSet, Host, Lobby, LobbyClient, LobbyClientMessage,
    LobbyClientPlayerUuid, LobbyMessage, LobbyParticipant, LobbyParticipantOf,
    LocalMultiplayerPlayerId, MessageAuthority, PlayerUUID, ReceivedEnsembleMessage, SendMode,
};

/// Registers messages the host passes on with a filter.
pub trait RelayAppExt {
    /// Have the host pass `T` on, to whoever `filter` leaves in [`Relaying::to`] and no faster than
    /// `limit` for each sender.
    ///
    /// Say one by triggering [`RelayMessage`] on the lobby; everybody it reaches, the host
    /// included, reads it as a [`ReceivedEnsembleMessage<T>`] whose sender is the player who said
    /// it. Nothing else of `T` is registered, so nobody can send one around the host.
    ///
    /// `filter` is a system run on the host for every message, its own included. It can also refuse
    /// a message by clearing `to`, and change it: the host's copy is what is sent.
    ///
    /// ```rust,ignore
    /// app.register_relayed_message::<TeamChat, _>("team_chat", RelayLimit::new(2.0, 6.0), to_the_team);
    ///
    /// fn to_the_team(InMut(said): InMut<Relaying<TeamChat>>, teams: Query<(&PlayerOwned, &Team)>) {
    ///     let team = |who| teams.iter().find(|(owner, _)| owner.0 == who).map(|(_, team)| *team);
    ///     let speaker = team(said.from);
    ///     said.to.retain(|who| team(*who) == speaker);
    ///     said.message.text.truncate(120);
    /// }
    /// ```
    fn register_relayed_message<T: EnsembleMessage, M>(
        &mut self,
        wire_name: &'static str,
        limit: RelayLimit,
        filter: impl IntoSystem<InMut<'static, Relaying<T>>, (), M> + 'static,
    ) -> &mut Self;
}

/// How fast one sender's messages are passed on. What is over it is dropped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RelayLimit {
    /// Messages a second, in the long run.
    pub per_second: f32,
    /// How many may come at once after a silence.
    pub burst: f32,
}

impl RelayLimit {
    pub const fn new(per_second: f32, burst: f32) -> Self {
        Self { per_second, burst }
    }
}

/// A message the host is about to pass on, for the filter of [`RelayAppExt`].
#[derive(Debug)]
pub struct Relaying<T> {
    /// Who said it, as the transport knows them.
    pub from: PlayerUUID,
    /// What is sent. What the filter changes, everybody hears changed.
    pub message: T,
    /// Who hears it: every player of the lobby, the speaker and the host included, until the
    /// filter takes some away.
    pub to: Vec<PlayerUUID>,
}

/// Say `message` to whoever the host's filter lets hear it. Trigger it on the lobby, as a
/// [`LobbyMessage`]. See [`RelayAppExt::register_relayed_message`].
#[derive(EntityEvent, Debug)]
pub struct RelayMessage<T: EnsembleMessage> {
    pub entity: Entity,
    pub message: T,
    pub send_mode: SendMode,
}

impl<T: EnsembleMessage> RelayMessage<T> {
    pub fn new(entity: Entity, message: T) -> Self {
        Self {
            entity,
            message,
            send_mode: SendMode::Reliable,
        }
    }

    /// For a voice: late is worse than lost.
    pub fn new_unreliable(entity: Entity, message: T) -> Self {
        Self {
            entity,
            message,
            send_mode: SendMode::Unreliable,
        }
    }
}

/// On the wire, both ways. From a client, `from` is whatever it wrote and is not read; from the
/// host it is who said it.
#[derive(Message, Clone, Debug, Serialize, Deserialize)]
struct Relayed<T> {
    from: PlayerUUID,
    message: T,
    send_mode: SendMode,
}

#[derive(Resource)]
struct Relay<T: EnsembleMessage> {
    limit: RelayLimit,
    filter: SystemId<InMut<'static, Relaying<T>>>,
    /// What each sender has left, and as of when.
    allowance: HashMap<PlayerUUID, (f32, Duration)>,
}

impl RelayLimit {
    /// Whether `sender` may say one more thing at `now`.
    fn take(
        self,
        allowance: &mut HashMap<PlayerUUID, (f32, Duration)>,
        sender: PlayerUUID,
        now: Duration,
    ) -> bool {
        let refilled = |(left, at): (f32, Duration)| {
            (left + now.saturating_sub(at).as_secs_f32() * self.per_second).min(self.burst)
        };
        // One that is full again says nothing a new one does not.
        allowance.retain(|_, state| refilled(*state) < self.burst);
        let left = allowance.get(&sender).map_or(self.burst, |s| refilled(*s));
        let passes = left >= 1.0;
        allowance.insert(sender, (if passes { left - 1.0 } else { left }, now));
        passes
    }
}

impl RelayAppExt for App {
    fn register_relayed_message<T: EnsembleMessage, M>(
        &mut self,
        wire_name: &'static str,
        limit: RelayLimit,
        filter: impl IntoSystem<InMut<'static, Relaying<T>>, (), M> + 'static,
    ) -> &mut Self {
        let filter = self.world_mut().register_system(filter);
        // A control message, so that a broadcast envelope cannot carry one past the filter.
        self.register_control_message_type::<Relayed<T>>(wire_name, MessageAuthority::HostOnly)
            .add_message::<ReceivedEnsembleMessage<T>>()
            .insert_resource(Relay::<T> {
                limit,
                filter,
                allowance: HashMap::default(),
            })
            .add_observer(say::<T>)
            .add_systems(PreUpdate, hear::<T>.after(EnsembleSet::ReceivePackets))
    }
}

fn say<T: EnsembleMessage>(
    said: On<RelayMessage<T>>,
    mut commands: Commands,
    local_player: Option<Res<LocalMultiplayerPlayerId>>,
    hosted: Query<(), (With<Lobby>, With<Host>)>,
) {
    let Some(from) = local_player.map(|player| player.0) else {
        return;
    };
    let relayed = Relayed {
        from,
        message: said.message.clone(),
        send_mode: said.send_mode,
    };
    if hosted.contains(said.entity) {
        commands.queue(move |world: &mut World| pass_on(world, from, relayed));
    } else {
        let send_mode = said.send_mode;
        commands.entity(said.entity).trigger(|entity| LobbyMessage {
            entity,
            message: relayed,
            send_mode,
        });
    }
}

/// On the host, what clients said, to pass on; on a client, what the host passed on.
fn hear<T: EnsembleMessage>(world: &mut World) {
    let heard: Vec<_> = world
        .resource_mut::<Messages<ReceivedEnsembleMessage<Relayed<T>>>>()
        .drain()
        .collect();
    if heard.is_empty() {
        return;
    }
    let hosting = world
        .query_filtered::<(), (With<Lobby>, With<Host>)>()
        .iter(world)
        .next()
        .is_some();
    for heard in heard {
        if !hosting {
            world.write_message(ReceivedEnsembleMessage {
                sender: Some(heard.message.from),
                message: heard.message.message,
                received_at: heard.received_at,
            });
        } else if let Some(sender) = heard.sender {
            pass_on(world, sender, heard.message);
        }
    }
}

fn pass_on<T: EnsembleMessage>(world: &mut World, from: PlayerUUID, said: Relayed<T>) {
    let now = world.resource::<Time<Real>>().elapsed();
    let mut relay = world.resource_mut::<Relay<T>>();
    let (limit, filter) = (relay.limit, relay.filter);
    if !limit.take(&mut relay.allowance, from, now) {
        debug!(
            "{from:#x} is over the limit of {}; not passed on",
            std::any::type_name::<T>()
        );
        return;
    }
    let Ok(lobby) = world
        .query_filtered::<Entity, (With<Lobby>, With<Host>)>()
        .single(world)
    else {
        return;
    };
    let to = world
        .query::<(&LobbyParticipant, &LobbyParticipantOf)>()
        .iter(world)
        .filter(|(_, of)| of.0 == lobby)
        .map(|(participant, _)| participant.player_uuid)
        .collect();
    let mut relaying = Relaying {
        from,
        message: said.message,
        to,
    };
    if let Err(error) = world.run_system_with(filter, &mut relaying) {
        warn!("the filter of a relayed message did not run, so nobody hears it: {error}");
        return;
    }

    let Relaying { message, to, .. } = relaying;
    let clients: Vec<Entity> = world
        .query_filtered::<(Entity, &LobbyClientPlayerUuid), With<LobbyClient>>()
        .iter(world)
        .filter(|(_, uuid)| to.contains(&uuid.0))
        .map(|(client, _)| client)
        .collect();
    for entity in clients {
        world.trigger(LobbyClientMessage {
            entity,
            message: Relayed {
                from,
                message: message.clone(),
                send_mode: said.send_mode,
            },
            send_mode: said.send_mode,
        });
    }
    let local = world
        .get_resource::<LocalMultiplayerPlayerId>()
        .map(|p| p.0);
    if local.is_some_and(|local| to.contains(&local)) {
        world.write_message(ReceivedEnsembleMessage {
            sender: Some(from),
            message,
            received_at: crate::Instant::now(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_passes_and_a_flood_does_not() {
        let limit = RelayLimit::new(55.0, 30.0);
        let mut allowance = HashMap::default();
        let at = Duration::from_millis;
        // Fifty a second for ten seconds, in bunches of ten.
        for bunch in 0..50 {
            for _ in 0..10 {
                assert!(limit.take(&mut allowance, 1, at(bunch * 200)));
            }
        }
        let flood = (0..1000)
            .filter(|i| limit.take(&mut allowance, 2, at(20_000 + i)))
            .count();
        assert!((80..=90).contains(&flood), "{flood} of 1000 in a second");
        // And nobody's flood is charged to anybody else, nor kept once it is over.
        assert!(limit.take(&mut allowance, 1, at(21_000)));
        assert!(limit.take(&mut allowance, 1, at(60_000)));
        assert_eq!(allowance.len(), 1);
    }
}
