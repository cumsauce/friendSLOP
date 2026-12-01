//! Pile pregnancies (#481 by just meat and cheese): every smooch pile (the
//! sesbian lex, #1) gets at least one person pregnant.
//!
//! Once a pile with two or more people heats up, the server picks one of them
//! as the mother and a random other player as the baby. The baby is pulled
//! into the womb: their body is held inside the mother's (hidden), so their
//! ears ride along and they hear voice chat around the womb, with a pink womb
//! curtain over their screen. The mother grows a belly. After a minute the
//! water breaks and the baby is born at her feet, stays baby-sized for twenty
//! minutes and talks squeaky over voice chat (the mic is pitched up,
//! `voice_out::SQUEAK`). Comedy, never explicit.
//!
//! The server owns it all: [`Pregnant`] on the mother's `Player`, [`InWomb`]
//! on the baby's while inside, [`Newborn`] after. Everything sits on players
//! and follows them anywhere, like the pile itself.

use std::sync::atomic::Ordering;

use bevy::prelude::*;
use bevy_replicon::prelude::*;
use serde::{Deserialize, Serialize};

use super::sesbian_lex::SesbianLex;
use crate::AppState;
use crate::features::fps::{Walker, teleport};
use crate::hud::Toast;
use crate::people::{CharacterRig, RigRoot};
use crate::player::{LocalPlayer, Player};

/// Tuning numbers: `assets/data/side/pregnancy.ron` (read at run time, edit without a rebuild).
#[derive(Deserialize, Default, Debug, Clone)]
pub struct Tuning {
    /// The pile's heat at which someone falls pregnant.
    pub conceive_heat: u32,
    /// Seconds in the womb before the water breaks.
    pub womb_secs: u32,
    /// Seconds a newborn stays a baby.
    pub baby_secs: u32,
    /// A newborn's body size (1 = grown up).
    pub baby_scale: f32,
}

pub static TUNING: friendslop_data::Data<Tuning> =
    friendslop_data::Data::ron("data/side/pregnancy.ron");

/// On the mother's `Player`: who's inside and seconds until the water breaks.
#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Pregnant {
    pub baby: u64,
    pub due: u32,
}

/// On the baby's `Player` while in the womb.
#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct InWomb {
    pub mother: u64,
}

/// On a newborn's `Player`: seconds left as a baby.
#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Newborn {
    pub left: u32,
}

/// Server-local: this pile has already made its baby.
#[derive(Component)]
struct Conceived;

/// Server-local: time towards the next one-second tick.
#[derive(Resource, Default)]
struct Clock(f32);

/// Pick the mother (a pile member) and baby (any other free player), from
/// `roll` (any number; the server passes a time-based one). `busy` players
/// are already pregnant or in a womb. `None` when nobody fits.
pub fn pick(pile: &[u64], players: &[u64], busy: &[u64], roll: u64) -> Option<(u64, u64)> {
    let mothers: Vec<u64> = pile.iter().copied().filter(|p| !busy.contains(p)).collect();
    if mothers.is_empty() {
        return None;
    }
    let mother = mothers[(roll % mothers.len() as u64) as usize];
    let babies: Vec<u64> = players
        .iter()
        .copied()
        .filter(|p| *p != mother && !busy.contains(p))
        .collect();
    if babies.is_empty() {
        return None;
    }
    let baby = babies[((roll / 7) % babies.len() as u64) as usize];
    Some((mother, baby))
}

pub fn protocol(app: &mut App) {
    app.replicate::<Pregnant>()
        .replicate::<InWomb>()
        .replicate::<Newborn>()
        .init_resource::<Clock>()
        .add_systems(
            Update,
            (conceive, tick, hold_in_womb)
                .chain()
                .run_if(in_state(ServerState::Running)),
        );
}

pub fn plugin(app: &mut App) {
    app.add_systems(
        Update,
        (belly, baby_bodies, womb_curtain, squeaky, news).run_if(in_state(AppState::InGame)),
    )
    .add_systems(OnExit(AppState::InGame), |_: Commands| {
        friendslop_base::voice_out::SQUEAK.store(false, Ordering::Relaxed);
    });
}

/// Server: a hot enough pile makes a baby (once per pile).
fn conceive(
    mut commands: Commands,
    time: Res<Time>,
    piles: Query<(Entity, &SesbianLex), Without<Conceived>>,
    players: Query<(Entity, &Player, Has<Pregnant>, Has<InWomb>)>,
) {
    let t = TUNING.get();
    for (pile_e, pile) in &piles {
        if pile.participants.len() < 2 || pile.heat < t.conceive_heat {
            continue;
        }
        commands.entity(pile_e).insert(Conceived);
        let ids: Vec<u64> = players.iter().map(|(_, p, ..)| p.id).collect();
        let busy: Vec<u64> = players
            .iter()
            .filter(|(_, _, a, b)| *a || *b)
            .map(|(_, p, ..)| p.id)
            .collect();
        let roll = time.elapsed().as_micros() as u64;
        let Some((mother, baby)) = pick(&pile.participants, &ids, &busy, roll) else {
            continue;
        };
        for (e, p, ..) in &players {
            if p.id == mother {
                commands.entity(e).insert(Pregnant {
                    baby,
                    due: t.womb_secs,
                });
            } else if p.id == baby {
                commands
                    .entity(e)
                    .remove::<Newborn>()
                    .insert(InWomb { mother });
            }
        }
    }
}

/// Server: once a second, count down to births and to growing up.
fn tick(
    mut commands: Commands,
    time: Res<Time>,
    mut clock: ResMut<Clock>,
    mut mothers: Query<(Entity, &Player, &mut Pregnant)>,
    mut newborns: Query<(Entity, &mut Newborn)>,
    wombs: Query<(Entity, &Player, &InWomb)>,
    mut walkers: Query<(&Player, &mut Walker, Option<&mut crate::kcc::Kcc>)>,
) {
    // A baby whose mother left the game is born on the spot.
    for (e, _, womb) in &wombs {
        if !mothers.iter().any(|(_, p, _)| p.id == womb.mother) {
            commands.entity(e).remove::<InWomb>().insert(Newborn {
                left: TUNING.get().baby_secs,
            });
        }
    }
    clock.0 += time.delta_secs();
    if clock.0 < 1.0 {
        return;
    }
    clock.0 -= 1.0;
    for (e, mut n) in &mut newborns {
        n.left = n.left.saturating_sub(1);
        if n.left == 0 {
            commands.entity(e).remove::<Newborn>();
        }
    }
    for (e, mother, mut preg) in &mut mothers {
        preg.due = preg.due.saturating_sub(1);
        if preg.due > 0 {
            continue;
        }
        // The water breaks: the baby comes out in front of the mother.
        commands.entity(e).remove::<Pregnant>();
        let Some((at, yaw)) = walkers
            .iter()
            .find(|(p, ..)| p.id == mother.id)
            .map(|(_, w, _)| (w.pos, w.yaw))
        else {
            continue;
        };
        for (baby_e, p, _) in &wombs {
            if p.id != preg.baby {
                continue;
            }
            commands.entity(baby_e).remove::<InWomb>().insert(Newborn {
                left: TUNING.get().baby_secs,
            });
            if let Some((_, mut w, kcc)) = walkers.iter_mut().find(|(q, ..)| q.id == p.id) {
                let front = Vec3::new(-yaw.sin(), 0.0, -yaw.cos()) * 1.2;
                let mut kcc = kcc;
                teleport(&mut w, None, kcc.as_deref_mut(), at + front, yaw);
            }
        }
    }
}

/// Server: a baby in the womb stays inside its mother.
fn hold_in_womb(
    wombs: Query<(&Player, &InWomb)>,
    mut walkers: Query<(&Player, &mut Walker, Option<&mut crate::kcc::Kcc>)>,
) {
    for (baby, womb) in &wombs {
        let Some((at, yaw)) = walkers
            .iter()
            .find(|(p, ..)| p.id == womb.mother)
            .map(|(_, w, _)| (w.pos, w.yaw))
        else {
            continue;
        };
        if let Some((_, mut w, mut kcc)) = walkers.iter_mut().find(|(p, ..)| p.id == baby.id)
            && w.pos.distance_squared(at) > 1e-4
        {
            teleport(&mut w, None, kcc.as_deref_mut(), at, yaw);
        }
    }
}

/// The belly on a pregnant player.
#[derive(Component)]
struct Belly(Entity);

/// Everyone: pregnant bodies wear the modeler belly (growing towards the
/// birth); it goes when the baby's out.
fn belly(
    mut commands: Commands,
    assets: Option<Res<AssetServer>>,
    pregnant: Query<(Entity, &Pregnant, &CharacterRig)>,
    mut bellies: Query<(Entity, &Belly, &ChildOf, &mut Transform)>,
) {
    let womb = TUNING.get().womb_secs.max(1) as f32;
    for (e, belly, parent, mut tf) in &mut bellies {
        match pregnant.get(belly.0) {
            Ok((_, p, rig)) if rig.0 == parent.parent() => {
                let grown = 1.0 - p.due as f32 / womb;
                tf.scale = Vec3::splat(0.7 + 0.6 * grown);
            }
            _ => commands.entity(e).despawn(),
        }
    }
    let Some(assets) = assets else { return };
    for (player, _, rig) in &pregnant {
        if bellies.iter().any(|(_, b, ..)| b.0 == player) {
            continue;
        }
        commands.spawn((
            Belly(player),
            WorldAssetRoot(
                assets
                    .load(GltfAssetLabel::Scene(0).from_asset("models/people/pregnant-belly.gltf")),
            ),
            // Body front is -Z; the waist sits about this high on the rig.
            Transform::from_xyz(0.0, 0.95, -0.16).with_scale(Vec3::splat(0.7)),
            ChildOf(rig.0),
        ));
    }
}

/// Everyone: a baby in the womb is hidden; a newborn is baby-sized.
fn baby_bodies(
    players: Query<(&CharacterRig, Has<InWomb>, Has<Newborn>), With<Player>>,
    mut rigs: Query<(&mut Transform, &mut Visibility), With<RigRoot>>,
) {
    let small = TUNING.get().baby_scale;
    for (rig, womb, newborn) in &players {
        let Ok((mut tf, mut vis)) = rigs.get_mut(rig.0) else {
            continue;
        };
        vis.set_if_neq(if womb {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        });
        let want = Vec3::splat(if newborn { small } else { 1.0 });
        if tf.scale != want {
            tf.scale = want;
        }
    }
}

/// The womb curtain over your screen while you're inside.
#[derive(Component)]
struct WombCurtain;

fn womb_curtain(
    mut commands: Commands,
    me: Option<Res<LocalPlayer>>,
    players: Query<(&Player, &InWomb)>,
    mothers: Query<(&Player, &Pregnant)>,
    mut curtain: Query<(Entity, &Children), With<WombCurtain>>,
    mut texts: Query<&mut Text>,
) {
    let mine = me.and_then(|me| players.iter().find(|(p, _)| p.id == me.0));
    let Some((_, womb)) = mine else {
        for (e, _) in &curtain {
            commands.entity(e).despawn();
        }
        return;
    };
    let due = mothers
        .iter()
        .find(|(p, _)| p.id == womb.mother)
        .map_or(0, |(_, m)| m.due);
    let line = format!(
        "You're in player {}'s womb. You can hear everything around you.\nThe water breaks in {due}s.",
        womb.mother
    );
    if let Ok((_, kids)) = curtain.single_mut() {
        for k in kids.iter() {
            if let Ok(mut t) = texts.get_mut(k)
                && t.0 != line
            {
                t.0.clone_from(&line);
            }
        }
        return;
    }
    commands.spawn((
        WombCurtain,
        crate::areas::Global,
        DespawnOnExit(AppState::InGame),
        Node {
            position_type: PositionType::Absolute,
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            ..default()
        },
        BackgroundColor(Color::srgba(0.55, 0.08, 0.18, 0.88)),
        GlobalZIndex(5),
        children![(
            Text::new(line),
            TextLayout::justify(Justify::Center),
            TextColor(Color::srgb(1.0, 0.85, 0.9)),
        )],
    ));
}

/// Your voice squeaks while you're a newborn.
fn squeaky(me: Option<Res<LocalPlayer>>, newborns: Query<&Player, With<Newborn>>) {
    let on = me.is_some_and(|me| newborns.iter().any(|p| p.id == me.0));
    friendslop_base::voice_out::SQUEAK.store(on, Ordering::Relaxed);
}

/// Tell people what just happened to them.
fn news(
    me: Option<Res<LocalPlayer>>,
    toast: Option<ResMut<Toast>>,
    pregnant: Query<&Player, Added<Pregnant>>,
    born: Query<&Player, Added<Newborn>>,
    grown: Query<&Player, (With<Player>, Without<Newborn>, Without<InWomb>)>,
    mut was_baby: Local<bool>,
) {
    let (Some(me), Some(mut toast)) = (me, toast) else {
        return;
    };
    if pregnant.iter().any(|p| p.id == me.0) {
        toast.show("The pile got you pregnant! Your water breaks in a minute.");
    }
    if born.iter().any(|p| p.id == me.0) {
        toast.show("Waaah! You're born. Baby body and baby voice for 20 minutes.");
        *was_baby = true;
    } else if *was_baby && grown.iter().any(|p| p.id == me.0) {
        toast.show("You grew up.");
        *was_baby = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mother_from_the_pile_baby_from_anyone_else() {
        for roll in 0..50 {
            let (m, b) = pick(&[1, 2], &[0, 1, 2, 3], &[], roll).expect("someone fits");
            assert!([1, 2].contains(&m));
            assert_ne!(m, b);
        }
        assert_eq!(pick(&[1], &[1], &[], 0), None, "no baby when you're alone");
    }

    #[test]
    fn busy_players_are_skipped() {
        assert_eq!(pick(&[1, 2], &[1, 2, 3], &[1, 3], 5), None);
        assert_eq!(pick(&[1, 2], &[1, 2, 3], &[1], 5), Some((2, 3)));
    }
}
