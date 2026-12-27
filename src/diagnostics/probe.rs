//! Where a frame's time goes, measured as it happens.
//!
//! - **The main thread**: marks between the main schedules ([`FrameMark`]). The simulation's share
//!   is the fixed timestep's loop, or what the game says it is ([`SimulationTime`]).
//! - **The render thread**: marks in its `Render` schedule. Taking the window's next picture and
//!   handing it over are where the driver holds the thread until the graphics card or the display is
//!   ready: counted as waiting, not as work.
//! - **The graphics card**: a timestamp written between the parts of a frame (`GpuTimer`), read
//!   back a few frames later — natively, where the driver has timestamp queries, and only while the
//!   panel is open. Never in a browser (WebGL2 has none).
//!
//! The marks cost a clock read each (ten a frame), so they are always on: the graphs hold the last
//! seconds from the moment the panel opens.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bevy::app::{MainScheduleOrder, RunFixedMainLoop};
use bevy::ecs::schedule::ScheduleLabel;
use bevy::platform::time::Instant;
use bevy::prelude::*;
use bevy::render::renderer::{RenderGraph, RenderGraphSystems};
use bevy::render::view::prepare_windows;
use bevy::render::{Render, RenderApp, RenderSystems};

/// How long the game has spent simulating since it started, for a simulation that does not run in
/// Bevy's fixed timestep (or that shares it with other work). It only ever grows: the panel takes
/// what each frame added. `None` (the default): the panel times `RunFixedMainLoop` itself.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SimulationTime(pub Option<Duration>);

/// One frame's times (ms).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameParts {
    /// From this frame's start to the next one's.
    pub frame: f32,
    /// The main thread's: the simulation's ticks, the rest of the game, then what is on screen
    /// (animation, layout, what is in view).
    pub main: [f32; 3],
    /// The render thread's: getting the frame ready, then writing and sending the draw calls.
    pub render: [f32; 2],
    /// The graphics card's, where it is measured:
    ///
    /// 0. the shadow maps, every light's and every camera's, with the culling before them;
    /// 1. the solid objects: opaque and cut-out ones, their depth or deferred prepass and what is
    ///    worked out from it (ambient occlusion), and the sky;
    /// 2. the see-through ones: blended (sprites too) and transmissive;
    /// 3. the objects of the cameras that draw over another's picture, solid or not (a first-person
    ///    arm's, a map's);
    /// 4. the post-processing, every camera's;
    /// 5. the interface, and the picture's copy to the window.
    pub gpu: Option<[f32; 6]>,
}

pub(super) const MAIN_PARTS: [&str; 3] = ["Simulation", "Game", "Scene & layout"];
pub(super) const RENDER_PARTS: [&str; 2] = ["Preparation", "Draw calls"];
/// How many parts the graphics card's time has.
pub(super) const GPU_PARTS: usize = 6;

impl FrameParts {
    /// The processor's time for a frame: its busier thread's (they work side by side), or both one
    /// after the other in a browser.
    pub fn cpu(&self) -> f32 {
        let (main, render) = (self.main_thread(), self.render_thread());
        if cfg!(target_arch = "wasm32") {
            main + render
        } else {
            f32::max(main, render)
        }
    }

    pub fn main_thread(&self) -> f32 {
        self.main.iter().sum()
    }

    pub fn render_thread(&self) -> f32 {
        self.render.iter().sum()
    }

    pub fn gpu_total(&self) -> Option<f32> {
        self.gpu.map(|parts| parts.iter().sum())
    }
}

/// The render thread's and the graphics card's last times, shared by the two worlds.
#[derive(Resource, Clone, Default)]
struct Shared(Arc<SharedTimes>);

#[derive(Default)]
struct SharedTimes {
    /// The panel is open: time the graphics card.
    gpu_wanted: AtomicBool,
    times: Mutex<RenderTimes>,
}

#[derive(Default)]
struct RenderTimes {
    render: [f32; 2],
    gpu: Option<[f32; GPU_PARTS]>,
}

impl Shared {
    fn with<T>(&self, f: impl FnOnce(&mut RenderTimes) -> T) -> T {
        // A panic elsewhere leaves plain numbers behind: still good.
        f(&mut self
            .0
            .times
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()))
    }
}

/// Whether the graphics card is timed (the panel is open).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimeTheGpu(pub bool);

/// The last whole frame, and how many there have been.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct LastFrame {
    pub parts: FrameParts,
    pub count: u64,
}

/// The cuts between the main schedules.
#[derive(ScheduleLabel, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum FrameMark {
    Start,
    /// Around `RunFixedMainLoop`.
    Fixed,
    AfterFixed,
    /// Before `PostUpdate`.
    Scene,
    End,
}

/// When this frame reached its marks.
#[derive(Resource, Default)]
struct Marks {
    start: Option<Instant>,
    fixed: Option<Instant>,
    after_fixed: Option<Instant>,
    scene: Option<Instant>,
    end: Option<Instant>,
    /// [`SimulationTime`] at the frame's start.
    simulated: Option<Duration>,
}

/// The main world's marks.
pub fn plugin(app: &mut App) {
    fn mark(app: &mut App, label: FrameMark, set: fn(&mut Marks, Instant)) {
        app.add_systems(label, move |mut marks: ResMut<Marks>| {
            set(&mut marks, Instant::now());
        });
    }
    app.init_resource::<Shared>()
        .init_resource::<TimeTheGpu>()
        .init_resource::<LastFrame>()
        .init_resource::<SimulationTime>()
        .init_resource::<Marks>()
        .add_systems(FrameMark::Start, start_frame);
    mark(app, FrameMark::Fixed, |m, now| m.fixed = Some(now));
    mark(app, FrameMark::AfterFixed, |m, now| {
        m.after_fixed = Some(now);
    });
    mark(app, FrameMark::Scene, |m, now| m.scene = Some(now));
    mark(app, FrameMark::End, |m, now| m.end = Some(now));
    // An app that runs schedules of its own instead of Bevy's has no frame to time.
    let Some(mut order) = app.world_mut().get_resource_mut::<MainScheduleOrder>() else {
        return;
    };
    let around = [
        First.intern(),
        RunFixedMainLoop.intern(),
        PostUpdate.intern(),
        Last.intern(),
    ];
    if !around.iter().all(|label| order.labels.contains(label)) {
        return;
    }
    order.insert_before(First, FrameMark::Start);
    order.insert_before(RunFixedMainLoop, FrameMark::Fixed);
    order.insert_after(RunFixedMainLoop, FrameMark::AfterFixed);
    order.insert_before(PostUpdate, FrameMark::Scene);
    order.insert_after(Last, FrameMark::End);
}

/// The render world's, once every plugin is there.
pub fn finish(app: &mut App) {
    let shared = app.world().resource::<Shared>().clone();
    let Some(render) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    render
        .insert_resource(shared)
        .init_resource::<RenderMarks>()
        .add_systems(
            Render,
            (
                (|mut marks: ResMut<RenderMarks>| *marks = RenderMarks::starting_now())
                    .in_set(RenderSystems::ExtractCommands),
                (|mut marks: ResMut<RenderMarks>| marks.wait_starts())
                    .in_set(RenderSystems::PrepareViews)
                    .before(prepare_windows),
                (|mut marks: ResMut<RenderMarks>| marks.wait_ends())
                    .in_set(RenderSystems::PrepareViews)
                    .after(prepare_windows),
                rendered.in_set(RenderSystems::Cleanup),
            ),
        )
        .add_systems(
            RenderGraph,
            (
                (|mut marks: ResMut<RenderMarks>| marks.drawing = Some(Instant::now()))
                    .in_set(RenderGraphSystems::Begin),
                // What is left after the last submission is the hand-over to the display.
                (|mut marks: ResMut<RenderMarks>| marks.sent = Some(Instant::now()))
                    .in_set(RenderGraphSystems::Finish),
            ),
        );
    #[cfg(not(target_arch = "wasm32"))]
    gpu::install(render);
}

fn ms(duration: Duration) -> f32 {
    duration.as_secs_f32() * 1000.0
}

/// A frame starts: the one before it is whole.
fn start_frame(
    mut marks: ResMut<Marks>,
    mut last: ResMut<LastFrame>,
    shared: Res<Shared>,
    wanted: Res<TimeTheGpu>,
    simulation: Res<SimulationTime>,
) {
    let now = Instant::now();
    if let (Some(start), Some(scene), Some(end)) = (marks.start, marks.scene, marks.end) {
        let simulation = match (simulation.0, marks.simulated) {
            (Some(now), before) => ms(now.saturating_sub(before.unwrap_or(now))),
            (None, _) => match (marks.fixed, marks.after_fixed) {
                (Some(from), Some(to)) => ms(to - from),
                _ => 0.0,
            },
        };
        let (render, gpu) = shared.with(|times| (times.render, times.gpu));
        last.parts = FrameParts {
            frame: ms(now - start),
            main: [
                simulation,
                (ms(scene - start) - simulation).max(0.0),
                ms(end - scene),
            ],
            render,
            gpu: gpu.filter(|_| wanted.0),
        };
        last.count += 1;
    }
    *marks = Marks {
        start: Some(now),
        simulated: simulation.0,
        ..default()
    };
    if shared.0.gpu_wanted.swap(wanted.0, Ordering::Relaxed) && !wanted.0 {
        shared.with(|times| times.gpu = None);
    }
}

/// The render thread's marks this frame.
#[derive(Resource, Default)]
struct RenderMarks {
    start: Option<Instant>,
    waiting: Option<Instant>,
    /// How long it waited for the window's next picture (ms).
    waited: f32,
    drawing: Option<Instant>,
    sent: Option<Instant>,
}

impl RenderMarks {
    fn starting_now() -> Self {
        RenderMarks {
            start: Some(Instant::now()),
            ..default()
        }
    }

    fn wait_starts(&mut self) {
        self.waiting = Some(Instant::now());
    }

    fn wait_ends(&mut self) {
        self.waited += self.waiting.take().map_or(0.0, |since| ms(since.elapsed()));
    }
}

/// The render thread is done with a frame.
fn rendered(marks: Res<RenderMarks>, shared: Res<Shared>) {
    let (Some(start), Some(drawing), Some(sent)) = (marks.start, marks.drawing, marks.sent) else {
        return;
    };
    let render = [
        (ms(drawing - start) - marks.waited).max(0.0),
        ms(sent - drawing),
    ];
    shared.with(|times| times.render = render);
}

/// The graphics card's timestamps.
#[cfg(not(target_arch = "wasm32"))]
mod gpu {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU8, Ordering};

    use bevy::core_pipeline::core_2d::{main_opaque_pass_2d, main_transparent_pass_2d};
    use bevy::core_pipeline::core_3d::{main_opaque_pass_3d, main_transparent_pass_3d};
    use bevy::core_pipeline::schedule::{
        Core2d, Core2dSystems, Core3d, Core3dSystems, camera_driver,
    };
    use bevy::core_pipeline::upscaling::upscaling;
    use bevy::ecs::schedule::ScheduleConfigs;
    use bevy::ecs::system::ScheduleSystem;
    use bevy::prelude::*;
    use bevy::render::camera::ExtractedCamera;
    use bevy::render::render_resource::{
        Buffer, BufferDescriptor, BufferUsages, MapMode, WgpuFeatures,
    };
    use bevy::render::renderer::{
        CurrentView, RenderContext, RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue,
    };
    use bevy::ui_render::ui_pass;

    use super::{GPU_PARTS, Shared};

    /// Timestamps in a frame: enough for nine cameras, at most seven each.
    const MARKS: u32 = 64;
    /// Frames read back at once: the card is two or three behind.
    const SLOTS: usize = 6;
    const BYTES: u64 = MARKS as u64 * 8;

    /// What the card did since the timestamp before (its place in `FrameParts::gpu`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Part {
        Shadows = 0,
        Solid = 1,
        SeeThrough = 2,
        OtherCameras = 3,
        Effects = 4,
        Interface = 5,
    }

    impl Part {
        /// Whose time it is when the camera draws over another one's picture.
        fn of_camera(self, on_top: bool) -> Part {
            match self {
                Part::Solid | Part::SeeThrough if on_top => Part::OtherCameras,
                part => part,
            }
        }
    }

    const FREE: u8 = 0;
    const PENDING: u8 = 1;
    const READY: u8 = 2;
    const FAILED: u8 = 3;

    struct Slot {
        buffer: Buffer,
        state: Arc<AtomicU8>,
        parts: Vec<Part>,
    }

    /// The timestamps and where they are read back; made the first time the panel opens.
    #[derive(Resource)]
    struct GpuTimer {
        set: wgpu::QuerySet,
        resolved: Buffer,
        slots: Vec<Slot>,
        /// Milliseconds per count.
        period: f32,
        /// This frame's timestamps after its first: what each one closes.
        parts: Vec<Part>,
        /// The slot this frame's go into (`None`: not timed).
        into: Option<usize>,
    }

    /// The driver has no timestamps between passes.
    #[derive(Resource)]
    struct NotTimed;

    pub(super) fn install(render: &mut SubApp) {
        render.add_systems(
            RenderGraph,
            (
                begin.in_set(RenderGraphSystems::Begin),
                resolve
                    .in_set(RenderGraphSystems::Render)
                    .after(camera_driver),
                read_back.in_set(RenderGraphSystems::Finish),
            ),
        );
        // Between Bevy's render passes. Inside one there is no cutting: its opaque pass draws the
        // solid objects, the cut-out ones and the skybox in a single `RenderPass`.
        let shadows = cut(Part::Shadows).before(Core3dSystems::Prepass);
        let solid = cut(Part::Solid)
            .after(main_opaque_pass_3d)
            .before(main_transparent_pass_3d);
        // The sun's shadow maps are drawn in each camera's own schedule, in no fixed order with its
        // prepass until this gives them one. With occlusion culling there is a second round of them
        // after the prepass.
        #[cfg(feature = "netdebug_3d")]
        let (shadows, solid) = {
            use bevy::pbr::{
                EARLY_SHADOW_PASS, LATE_SHADOW_PASS, main_build_indirect_parameters,
                main_transmissive_pass_3d, per_view_shadow_pass, shared_shadow_pass,
            };
            render.add_systems(
                Core3d,
                (
                    cut(Part::Solid)
                        .after(Core3dSystems::Prepass)
                        .before(per_view_shadow_pass::<LATE_SHADOW_PASS>)
                        .before(shared_shadow_pass::<LATE_SHADOW_PASS>),
                    cut(Part::Shadows)
                        .after(per_view_shadow_pass::<LATE_SHADOW_PASS>)
                        .after(shared_shadow_pass::<LATE_SHADOW_PASS>)
                        .before(main_build_indirect_parameters)
                        .before(Core3dSystems::MainPass),
                )
                    .chain(),
            );
            (
                shadows
                    .after(per_view_shadow_pass::<EARLY_SHADOW_PASS>)
                    .after(shared_shadow_pass::<EARLY_SHADOW_PASS>),
                solid.before(main_transmissive_pass_3d),
            )
        };
        render.add_systems(
            Core3d,
            (
                shadows,
                solid,
                cut(Part::SeeThrough)
                    .after(Core3dSystems::MainPass)
                    .before(Core3dSystems::EarlyPostProcess),
                cut(Part::Effects)
                    .after(Core3dSystems::PostProcess)
                    .before(ui_pass)
                    .before(upscaling),
                cut(Part::Interface).after(upscaling),
            ),
        );
        render.add_systems(
            Core2d,
            (
                cut(Part::Shadows).before(Core2dSystems::Prepass),
                cut(Part::Solid)
                    .after(main_opaque_pass_2d)
                    .before(main_transparent_pass_2d),
                cut(Part::SeeThrough)
                    .after(Core2dSystems::MainPass)
                    .before(Core2dSystems::EarlyPostProcess),
                cut(Part::Effects)
                    .after(Core2dSystems::PostProcess)
                    .before(ui_pass)
                    .before(upscaling),
                cut(Part::Interface).after(upscaling),
            ),
        );
    }

    fn make(device: &RenderDevice, queue: &RenderQueue) -> Option<GpuTimer> {
        let wanted = WgpuFeatures::TIMESTAMP_QUERY | WgpuFeatures::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        if !device.features().contains(wanted) {
            return None;
        }
        let buffer = |label, usage| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: BYTES,
                usage,
                mapped_at_creation: false,
            })
        };
        Some(GpuTimer {
            set: device
                .wgpu_device()
                .create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("frame timestamps"),
                    ty: wgpu::QueryType::Timestamp,
                    count: MARKS,
                }),
            resolved: buffer(
                "frame timestamps",
                BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC,
            ),
            slots: (0..SLOTS)
                .map(|_| Slot {
                    buffer: buffer(
                        "frame timestamps, read back",
                        BufferUsages::COPY_DST | BufferUsages::MAP_READ,
                    ),
                    state: Arc::new(AtomicU8::new(FREE)),
                    parts: Vec::new(),
                })
                .collect(),
            period: queue.get_timestamp_period() / 1.0e6,
            parts: Vec::new(),
            into: None,
        })
    }

    /// Take in the frames that came back, and write this one's first timestamp.
    fn begin(
        mut commands: Commands,
        shared: Res<Shared>,
        timer: Option<ResMut<GpuTimer>>,
        not_timed: Option<Res<NotTimed>>,
        device: Res<RenderDevice>,
        queue: Res<RenderQueue>,
        mut context: RenderContext,
    ) {
        let wanted = shared.0.gpu_wanted.load(Ordering::Relaxed);
        let Some(mut timer) = timer else {
            if wanted && not_timed.is_none() {
                match make(&device, &queue) {
                    Some(timer) => commands.insert_resource(timer),
                    None => commands.insert_resource(NotTimed),
                }
            }
            return;
        };
        let timer = &mut *timer;
        for slot in &mut timer.slots {
            match slot.state.load(Ordering::Acquire) {
                READY => {
                    let times: Option<Vec<u64>> =
                        slot.buffer.slice(..).get_mapped_range().ok().map(|bytes| {
                            bytes
                                .as_chunks::<8>()
                                .0
                                .iter()
                                .map(|b| u64::from_le_bytes(*b))
                                .collect()
                        });
                    slot.buffer.unmap();
                    slot.state.store(FREE, Ordering::Release);
                    if let Some(parts) =
                        times.and_then(|times| spans(&times, &slot.parts, timer.period))
                    {
                        shared.with(|t| t.gpu = Some(parts));
                    }
                }
                FAILED => slot.state.store(FREE, Ordering::Release),
                _ => {}
            }
        }
        timer.parts.clear();
        timer.into = wanted
            .then(|| {
                timer
                    .slots
                    .iter()
                    .position(|slot| slot.state.load(Ordering::Acquire) == FREE)
            })
            .flatten();
        if timer.into.is_some() {
            context.command_encoder().write_timestamp(&timer.set, 0);
        }
    }

    /// A system that writes a timestamp closing `part` of the camera being drawn.
    fn cut(part: Part) -> ScheduleConfigs<ScheduleSystem> {
        let system = move |timer: Option<ResMut<GpuTimer>>,
                           view: Option<Res<CurrentView>>,
                           cameras: Query<&ExtractedCamera>,
                           mut context: RenderContext| {
            let (Some(mut timer), Some(view)) = (timer, view) else {
                return;
            };
            // The lamps' shadow maps run this schedule too, each face as a view of its own, before
            // every camera: the first camera's shadows close them all.
            let Ok(camera) = cameras.get(view.0) else {
                return;
            };
            let at = timer.parts.len() as u32 + 1;
            if timer.into.is_none() || at >= MARKS {
                return;
            }
            timer
                .parts
                .push(part.of_camera(camera.sorted_camera_index_for_target > 0));
            context.command_encoder().write_timestamp(&timer.set, at);
        };
        system.into_configs()
    }

    /// Copy the frame's timestamps to where they can be read.
    fn resolve(timer: Option<ResMut<GpuTimer>>, mut context: RenderContext) {
        let Some(mut timer) = timer else { return };
        let timer = &mut *timer;
        let Some(slot) = timer.into.map(|i| &mut timer.slots[i]) else {
            return;
        };
        let count = timer.parts.len() as u32 + 1;
        slot.parts.clone_from(&timer.parts);
        let encoder = context.command_encoder();
        encoder.resolve_query_set(&timer.set, 0..count, &timer.resolved, 0);
        encoder.copy_buffer_to_buffer(&timer.resolved, 0, &slot.buffer, 0, u64::from(count) * 8);
    }

    /// Ask for them, now that the frame was sent.
    fn read_back(timer: Option<ResMut<GpuTimer>>) {
        let Some(mut timer) = timer else { return };
        let Some(i) = timer.into.take() else { return };
        let slot = &timer.slots[i];
        slot.state.store(PENDING, Ordering::Release);
        let state = slot.state.clone();
        slot.buffer.slice(..).map_async(MapMode::Read, move |got| {
            let now = if got.is_ok() { READY } else { FAILED };
            state.store(now, Ordering::Release);
        });
    }

    /// The parts' times (ms) from a frame's timestamps; `None` for a frame that makes no sense (the
    /// counter wrapped, or nothing was drawn).
    fn spans(times: &[u64], parts: &[Part], period: f32) -> Option<[f32; GPU_PARTS]> {
        let mut out = [0.0; GPU_PARTS];
        for (pair, part) in times.windows(2).zip(parts) {
            out[*part as usize] += pair[1].checked_sub(pair[0])? as f32 * period;
        }
        let total: f32 = out.iter().sum();
        (total > 0.0 && total < 10_000.0).then_some(out)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn timestamps_add_up_per_part_over_the_cameras() {
            use Part::*;
            // The world's camera, then one that draws an arm and the interface over it.
            let cuts = [Shadows, Solid, SeeThrough, Effects, Interface];
            let parts: Vec<Part> = [false, true]
                .iter()
                .flat_map(|&on_top| cuts.map(|part| part.of_camera(on_top)))
                .collect();
            // How long each took (µs), then their timestamps, and what an unused query holds.
            let took = [1000, 4000, 500, 2000, 0, 250, 700, 300, 125, 625];
            let mut times = vec![7u64];
            for t in took {
                times.push(times[times.len() - 1] + t);
            }
            let total = (times[took.len()] - times[0]) as f32 * 0.001;
            times.extend([0, 0]);
            let got = spans(&times, &parts, 0.001).unwrap();
            for (got, wanted) in got.iter().zip([1.25, 4.0, 0.5, 1.0, 2.125, 0.625]) {
                assert!((got - wanted).abs() < 1e-4, "{got} for {wanted}");
            }
            assert!((got.iter().sum::<f32>() - total).abs() < 1e-3);
            // A counter that went back, and a frame without a camera.
            assert_eq!(spans(&[5, 3], &[Solid], 1.0), None);
            assert_eq!(spans(&[5], &[], 1.0), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processors_time_is_its_busier_threads() {
        let parts = FrameParts {
            main: [1.0, 2.0, 1.5],
            render: [2.0, 1.0],
            ..default()
        };
        assert_eq!(parts.cpu(), 4.5);
    }

    /// The marks cut a frame where they should, whatever plugin adds schedules of its own.
    #[test]
    fn a_frame_is_cut_into_its_parts() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        plugin(&mut app);
        let nap = |ms: u64| move || std::thread::sleep(Duration::from_millis(ms));
        app.add_systems(RunFixedMainLoop, nap(5))
            .add_systems(Update, nap(8))
            .add_systems(PostUpdate, nap(3));
        for _ in 0..3 {
            app.update();
        }
        let last = *app.world().resource::<LastFrame>();
        assert_eq!(last.count, 2);
        let [simulation, game, scene] = last.parts.main;
        assert!(simulation >= 5.0, "{last:?}");
        assert!(game >= 8.0 && scene >= 3.0, "{last:?}");
        assert!(last.parts.frame >= simulation + game + scene, "{last:?}");
        assert_eq!(last.parts.gpu, None);
        // The game's own word for it.
        for total in [100, 142] {
            app.insert_resource(SimulationTime(Some(Duration::from_millis(total))));
            app.update();
        }
        let simulated = |app: &App| app.world().resource::<LastFrame>().parts.main[0];
        assert_eq!(simulated(&app), 42.0);
        app.update();
        assert_eq!(simulated(&app), 0.0);
    }
}
