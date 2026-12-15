use crate::{
    config::Animation,
    meter_display::{FlowView, INTERVAL, SEGMENTS},
    theme::AudioTheme as Theme,
};
use eframe::egui::{
    epaint::{CubicBezierShape, PathStroke},
    pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Stroke, Ui,
};
use linein_core::mixer::TrackSettings;
use std::{
    collections::{hash_map::Entry, HashMap},
    ops::Range,
    time::Duration,
};

const SHADOW: Color32 = Color32::from_rgb(15, 20, 25);
const BEZEL: Color32 = Color32::from_rgb(102, 117, 128);
const DORMANT: Color32 = Color32::from_rgb(82, 95, 107);
const SEND: Color32 = Color32::from_rgb(125, 199, 173);
const RETURN: Color32 = Color32::from_rgb(230, 186, 111);
const SOCKET_RADIUS: f32 = 5.0;
const CABLE_WIDTH: f32 = 1.8;
const DOT_SPEED: f64 = 66.0;
const DOT_SPACING: f32 = 68.0;
const FADE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Signal {
    pub(super) enabled: bool,
    pub(super) flow: FlowView,
}

impl Signal {
    fn merge(&mut self, signal: Self) {
        self.enabled |= signal.enabled;
        self.flow.level = self.flow.level.max(signal.flow.level);
        self.flow.moving |= signal.flow.moving;
    }
}

#[derive(Default)]
pub(super) struct BusSignals {
    pub(super) send: Signal,
    pub(super) returned: Signal,
    pub(super) output: Signal,
    pub(super) processing: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Jack {
    position: Pos2,
    input: bool,
    lane: usize,
    signal: Signal,
}

impl Jack {
    pub(super) fn passes(
        input: bool,
        settings: &TrackSettings,
        any_solo: bool,
        master_enabled: bool,
    ) -> bool {
        !settings.mute
            && settings.gain > 0.0
            && (if input {
                !any_solo || settings.solo
            } else {
                master_enabled
            })
    }

    pub(super) fn new(strip: Rect, input: bool, lane: usize, signal: Signal) -> Self {
        Self {
            position: pos2(
                if input { strip.right() } else { strip.left() },
                strip.top() + (strip.height() * 0.5).min(32.0),
            ),
            input,
            lane,
            signal,
        }
    }
}

struct Hub {
    plate: Rect,
    compact_rack: Option<Rect>,
    inlet: Pos2,
    outlet: Pos2,
}

impl Hub {
    fn new(plate: Rect, compact: bool) -> Self {
        let offset = if compact { 11.0 } else { 37.0 };
        let center = plate.center();
        Self {
            plate,
            compact_rack: compact.then(|| {
                Rect::from_center_size(pos2(center.x, plate.bottom() + 42.0), vec2(78.0, 24.0))
            }),
            inlet: pos2(plate.left() - offset, center.y),
            outlet: pos2(plate.right() + offset, center.y),
        }
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum CableId {
    Jack(bool, usize),
    Edge(bool, bool),
    Bus(BusCable),
    EffectGap(usize, bool),
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum BusCable {
    Inlet,
    Outlet,
    Send,
    Return,
}

#[derive(Default)]
struct EffectLayout {
    clip: Option<Rect>,
    cards: Vec<Rect>,
}

impl EffectLayout {
    fn gaps(&self, junction: f32) -> impl Iterator<Item = (usize, Range<f32>)> + '_ {
        self.clip
            .zip(self.cards.first())
            .into_iter()
            .flat_map(move |(clip, first)| {
                let lead = junction..first.top().clamp(clip.top(), clip.bottom());
                std::iter::once(lead).chain(self.cards.windows(2).map(move |pair| {
                    pair[0].bottom().max(clip.top())..pair[1].top().min(clip.bottom())
                }))
            })
            .enumerate()
            .filter(|(_, gap)| !gap.is_empty())
    }
}

struct EffectRails {
    send: Pos2,
    returned: Pos2,
    styles: [CableStyle; 2],
    inlet_length: f32,
}

impl EffectRails {
    fn paint_gap(&self, cables: &mut Cables, painter: &Painter, index: usize, gap: Range<f32>) {
        cables.paint(
            painter,
            CableId::EffectGap(index, false),
            straight(pos2(self.send.x, gap.start), pos2(self.send.x, gap.end)),
            self.styles[0],
            self.send.y - gap.start - self.inlet_length,
        );
        cables.paint(
            painter,
            CableId::EffectGap(index, true),
            straight(
                pos2(self.returned.x, gap.end),
                pos2(self.returned.x, gap.start),
            ),
            self.styles[1],
            gap.end - self.returned.y,
        );
    }
}

struct CablePath {
    points: [Pos2; 4],
    samples: Vec<(f32, Pos2)>,
}

impl CablePath {
    fn new(points: [Pos2; 4]) -> Self {
        let mut previous = points[0];
        let mut distance = 0.0;
        let samples = curve(points, Stroke::NONE)
            .flatten(Some(0.3))
            .into_iter()
            .map(|point| {
                distance += point.distance(previous);
                previous = point;
                (distance, point)
            })
            .collect();
        Self { points, samples }
    }

    fn length(&self) -> f32 {
        self.samples.last().map_or(0.0, |sample| sample.0)
    }

    fn at(&self, distance: f32) -> Pos2 {
        let upper = self.samples.partition_point(|sample| sample.0 <= distance);
        if upper == 0 {
            return self.points[0];
        }
        let (start, from) = self.samples[upper - 1];
        self.samples.get(upper).map_or(from, |&(end, to)| {
            from.lerp(to, (distance - start) / (end - start))
        })
    }
}

#[derive(Default)]
struct Fade {
    from: f32,
    target: f32,
    started_at: f64,
}

impl Fade {
    fn steady(value: f32) -> Self {
        Self {
            from: value,
            target: value,
            started_at: 0.0,
        }
    }

    fn opacity(&mut self, time: f64, visible: bool) -> f32 {
        self.update(time, f32::from(visible), |progress| {
            progress * progress * (3.0 - 2.0 * progress)
        })
    }

    fn update(&mut self, time: f64, target: f32, ease: impl FnOnce(f32) -> f32) -> f32 {
        let mut value = self.target;
        if self.from != self.target {
            let progress = ((time - self.started_at) / FADE.as_secs_f64()).clamp(0.0, 1.0) as f32;
            if progress < 1.0 {
                value = self.from + (self.target - self.from) * ease(progress);
            } else {
                self.from = self.target;
            }
        }
        if target != self.target {
            self.from = value;
            self.target = target;
            self.started_at = time;
        }
        value
    }
}

struct CableTint {
    connection: Fade,
    level: Fade,
    seen: u64,
}

#[derive(Clone, Copy)]
struct CableStyle {
    start: Color32,
    end: Color32,
    accent: Color32,
    moving: bool,
}

impl CableStyle {
    fn stroke(self, from: Pos2, to: Pos2) -> PathStroke {
        let direction = to - from;
        let length_squared = direction.length_sq();
        if self.start == self.end || length_squared < 1.0 {
            return PathStroke::new(CABLE_WIDTH, self.end);
        }
        let axis = direction / length_squared;
        PathStroke::new_uv(CABLE_WIDTH, move |_, point| {
            let position = (point - from).dot(axis).clamp(0.0, 1.0);
            self.start.lerp_to_gamma(self.end, position)
        })
    }
}

struct AnimatedCable {
    path: CablePath,
    dots: Fade,
    seen: u64,
}

#[derive(Default)]
struct Cables {
    tints: HashMap<CableId, CableTint>,
    paths: HashMap<CableId, AnimatedCable>,
    frame: u64,
    time: f64,
    travel: f32,
    rich: bool,
    animated: bool,
}

impl Cables {
    fn begin(&mut self, time: f64, animation: Animation) {
        self.frame = self.frame.wrapping_add(1);
        self.time = time;
        self.travel = (time * DOT_SPEED).rem_euclid(f64::from(DOT_SPACING)) as f32;
        self.rich = animation == Animation::Rich;
        self.animated = false;
    }

    fn style(&mut self, id: CableId, signal: Signal, accent: Color32) -> CableStyle {
        let target = signal.flow.level as f32 / SEGMENTS as f32;
        let tint = self.tints.entry(id).or_insert_with(|| CableTint {
            connection: Fade::steady(f32::from(signal.enabled)),
            level: Fade::steady(target),
            seen: self.frame,
        });
        tint.seen = self.frame;
        let connection = tint.connection.opacity(self.time, signal.enabled);
        if connection == 0.0 {
            tint.level = Fade::steady(target);
        }
        let level = tint
            .level
            .update(self.time, target, |progress| 1.0 - (1.0 - progress).powi(3));
        if !signal.enabled {
            tint.level = Fade::steady(level);
        }
        let shades = |level: f32| {
            let brightness = 0.55 + 0.43 * level;
            [
                accent.gamma_multiply(brightness * 0.78),
                accent.gamma_multiply(brightness),
            ]
        };
        let colors = shades(level);
        self.animated |= connection != tint.connection.target
            || (signal.enabled && level != target && colors != shades(target));
        let [start, end] = colors.map(|color| DORMANT.lerp_to_gamma(color, connection));
        CableStyle {
            start,
            end,
            accent,
            moving: signal.enabled && signal.flow.moving,
        }
    }

    fn paint(
        &mut self,
        painter: &Painter,
        id: CableId,
        points: [Pos2; 4],
        style: CableStyle,
        phase: f32,
    ) {
        let bounds = Rect::from_points(&points).expand(SOCKET_RADIUS);
        if !painter.clip_rect().intersects(bounds) {
            return;
        }
        painter.add(curve(points, Stroke::new(4.6_f32, SHADOW)));
        painter.add(curve(points, style.stroke(points[0], points[3])));
        let visible = self.rich && style.moving;
        if !visible && self.paths.is_empty() {
            return;
        }
        let cable = match self.paths.entry(id) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) if visible => entry.insert(AnimatedCable {
                path: CablePath::new(points),
                dots: Fade::default(),
                seen: self.frame,
            }),
            _ => return,
        };
        let opacity = cable.dots.opacity(self.time, visible);
        if !visible && opacity <= 0.0 {
            return;
        }
        cable.seen = self.frame;
        self.animated = true;
        if opacity <= 0.0 {
            return;
        }
        if cable.path.points != points {
            cable.path = CablePath::new(points);
        }
        let path = &cable.path;
        let mut distance = (self.travel + phase).rem_euclid(DOT_SPACING);
        let halo = style.accent.gamma_multiply(0.30 * opacity);
        let core = Theme::TEXT_PRIMARY.gamma_multiply(opacity);
        while distance < path.length() {
            let point = path.at(distance);
            painter.circle_filled(point, 3.6, halo);
            painter.circle_filled(point, 1.9, core);
            distance += DOT_SPACING;
        }
    }

    fn finish(&mut self) -> Option<Duration> {
        self.tints.retain(|_, tint| tint.seen == self.frame);
        self.paths.retain(|_, path| path.seen == self.frame);
        self.animated.then_some(INTERVAL)
    }
}

#[derive(Default)]
pub(super) struct Patchbay {
    hub: Option<Hub>,
    effects: EffectLayout,
    jacks: Vec<Jack>,
    edges: [[Option<Jack>; 2]; 2],
    cables: Cables,
}

impl Patchbay {
    pub(super) fn clear(&mut self) {
        self.hub = None;
        self.effects.clip = None;
        self.effects.cards.clear();
        self.jacks.clear();
        self.edges = [[None; 2]; 2];
    }

    pub(super) fn reserve_hub(&mut self, ui: &mut Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 73.0), Sense::hover());
        let plate = Rect::from_center_size(
            pos2(rect.center().x, rect.top() + 27.5),
            vec2(rect.width() - 48.0, 42.0),
        );
        self.hub = Some(Hub::new(plate, false));
    }

    pub(super) fn compact_hub(&mut self, area: Rect) {
        let plate = Rect::from_center_size(area.center() - vec2(0.0, 18.0), vec2(74.0, 42.0));
        self.hub = Some(Hub::new(plate, true));
    }

    pub(super) fn has_hub(&self) -> bool {
        self.hub.is_some()
    }

    pub(super) fn effect_viewport(&mut self, clip: Rect) {
        if clip.height() > 0.0 && clip.width() > 0.0 {
            self.effects.clip = Some(clip);
        }
    }

    pub(super) fn effect_card(&mut self, strip: Rect) {
        self.effects.cards.push(strip);
    }

    pub(super) fn jack(&mut self, clip: Rect, mut jack: Jack) {
        if clip.height() < SOCKET_RADIUS * 2.0 {
            return;
        }
        let top = clip.top() + SOCKET_RADIUS + 1.0;
        let bottom = (clip.bottom() - SOCKET_RADIUS - 1.0).max(top);
        if (top..=bottom).contains(&jack.position.y) {
            self.jacks.push(jack);
            return;
        }
        let below = jack.position.y > bottom;
        jack.position.y = if below { bottom } else { top };
        let edge = &mut self.edges[usize::from(!jack.input)][usize::from(below)];
        if let Some(edge) = edge {
            edge.signal.merge(jack.signal);
        } else {
            *edge = Some(jack);
        }
    }

    pub(super) fn paint(
        &mut self,
        ui: &Ui,
        animation: Animation,
        bus: BusSignals,
    ) -> Option<Duration> {
        self.cables.begin(ui.input(|input| input.time), animation);
        if let Some(hub) = &self.hub {
            let painter = ui.painter();
            for jack in &self.jacks {
                draw_route(
                    &mut self.cables,
                    painter,
                    hub,
                    *jack,
                    CableId::Jack(jack.input, jack.lane),
                );
            }
            for (side, edges) in self.edges.iter().enumerate() {
                for (boundary, jack) in edges.iter().enumerate() {
                    if let Some(jack) = jack {
                        draw_route(
                            &mut self.cables,
                            painter,
                            hub,
                            *jack,
                            CableId::Edge(side == 0, boundary != 0),
                        );
                    }
                }
            }
            draw_bus(&mut self.cables, ui, hub, &self.effects, bus);
        }
        self.cables.finish()
    }

    #[cfg(test)]
    pub(super) fn jack_count(&self) -> usize {
        self.jacks.len() + self.edges.iter().flatten().flatten().count()
    }

    #[cfg(test)]
    pub(super) fn edge_presence(&self) -> [[bool; 2]; 2] {
        self.edges.map(|edges| edges.map(|edge| edge.is_some()))
    }
}

fn draw_route(cables: &mut Cables, painter: &Painter, hub: &Hub, jack: Jack, id: CableId) {
    let (terminal, color) = if jack.input {
        (hub.inlet, SEND)
    } else {
        (hub.outlet, RETURN)
    };
    let (from, to) = if jack.input {
        (jack.position, terminal)
    } else {
        (terminal, jack.position)
    };
    let bend = ((to.x - from.x).abs() * 0.55).clamp(3.0, 40.0);
    let style = cables.style(id, jack.signal, color);
    cables.paint(
        painter,
        id,
        [from, from + vec2(bend, 0.0), to - vec2(bend, 0.0), to],
        style,
        match id {
            CableId::Jack(_, lane) => (lane % 5) as f32 * 7.0,
            _ => 0.0,
        },
    );
    socket(
        painter,
        jack.position,
        if jack.input { style.start } else { style.end },
    );
}

fn draw_bus(cables: &mut Cables, ui: &Ui, hub: &Hub, effects: &EffectLayout, bus: BusSignals) {
    let painter = ui.painter();
    faceplate(painter, hub.plate);
    let display = hub.plate.shrink2(vec2(12.0, 8.0));
    Theme::readout_well(ui, display, false);
    painter.text(
        display.center(),
        Align2::CENTER_CENTER,
        "总线",
        FontId::proportional(13.0),
        Theme::READOUT_INK,
    );
    if let Some(rack) = hub.compact_rack {
        faceplate(painter, rack);
        painter.text(
            rack.center() + vec2(0.0, 4.0),
            Align2::CENTER_CENTER,
            "效果链",
            FontId::proportional(11.0),
            Theme::READOUT_INK,
        );
    }

    let lower_edge = pos2(hub.plate.center().x, hub.plate.bottom() + 1.0);
    let spacing = if hub.compact_rack.is_some() {
        9.0
    } else {
        hub.plate.width() * 0.26
    };
    let send = lower_edge - vec2(spacing, 0.0);
    let returned = lower_edge + vec2(spacing, 0.0);
    let [send_signal, return_signal] = if bus.processing {
        [bus.send, bus.returned]
    } else {
        [Signal::default(); 2]
    };
    let send_style = cables.style(CableId::Bus(BusCable::Send), send_signal, SEND);
    let return_style = cables.style(CableId::Bus(BusCable::Return), return_signal, RETURN);
    let rails = EffectRails {
        send,
        returned,
        styles: [send_style, return_style],
        inlet_length: send.x - hub.inlet.x + send.y - hub.inlet.y,
    };
    if let Some(rack) = hub.compact_rack {
        let entry = rack.top() + 1.0;
        rails.paint_gap(cables, painter, 0, send.y..entry);
        socket(painter, pos2(send.x, entry), send_style.end);
        socket(painter, pos2(returned.x, entry), return_style.start);
    } else {
        for (index, gap) in effects.gaps(lower_edge.y) {
            rails.paint_gap(cables, painter, index, gap);
        }
    }
    socket(painter, send, send_style.start);
    socket(painter, returned, return_style.end);

    let inlet_contact = pos2(hub.plate.left() + 6.0, hub.inlet.y);
    let outlet_contact = pos2(hub.plate.right() - 6.0, hub.outlet.y);
    let inlet = CableId::Bus(BusCable::Inlet);
    let outlet = CableId::Bus(BusCable::Outlet);
    let inlet_style = cables.style(inlet, bus.send, SEND);
    let outlet_style = cables.style(outlet, bus.output, RETURN);
    cables.paint(
        painter,
        inlet,
        straight(hub.inlet, inlet_contact),
        inlet_style,
        0.0,
    );
    cables.paint(
        painter,
        outlet,
        straight(outlet_contact, hub.outlet),
        outlet_style,
        if bus.processing {
            -(outlet_contact.x - returned.x + returned.y - outlet_contact.y)
        } else {
            -hub.inlet.distance(outlet_contact)
        },
    );
    for (position, ink) in [
        (hub.inlet, inlet_style.start),
        (hub.outlet, outlet_style.end),
        (inlet_contact, inlet_style.end),
        (outlet_contact, outlet_style.start),
    ] {
        socket(painter, position, ink);
    }
}

fn straight(from: Pos2, to: Pos2) -> [Pos2; 4] {
    [from, from.lerp(to, 1.0 / 3.0), from.lerp(to, 2.0 / 3.0), to]
}

fn curve(points: [Pos2; 4], stroke: impl Into<PathStroke>) -> CubicBezierShape {
    CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, stroke)
}

fn faceplate(painter: &Painter, plate: Rect) {
    painter.rect_filled(plate.translate(vec2(0.0, 2.0)), 4.0, SHADOW);
    painter.rect_filled(plate, 4.0, Theme::PANEL_BG);
    painter.rect_stroke(plate, 4.0, Stroke::new(1.0_f32, BEZEL));
}

fn socket(painter: &Painter, position: Pos2, color: Color32) {
    painter.circle_filled(position, SOCKET_RADIUS, SHADOW);
    painter.circle_stroke(position, 4.1, Stroke::new(1.0_f32, BEZEL));
    painter.circle_filled(position, 2.4, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal(level: usize, moving: bool) -> Signal {
        Signal {
            enabled: true,
            flow: FlowView { level, moving },
        }
    }

    #[test]
    fn scroll_boundaries_merge_activity_and_keep_visible_jacks_separate() {
        let mut bay = Patchbay::default();
        let clip = Rect::from_min_max(pos2(0.0, 100.0), pos2(300.0, 400.0));
        for input in [true, false] {
            for (lane, (y, flow)) in [
                (15.0, signal(0, true)),
                (45.0, signal(12, false)),
                (210.0, signal(3, true)),
                (470.0, signal(9, true)),
                (540.0, Signal::default()),
            ]
            .into_iter()
            .enumerate()
            {
                let strip = Rect::from_min_size(pos2(30.0, y), vec2(80.0, 40.0));
                bay.jack(clip, Jack::new(strip, input, lane, flow));
            }
        }
        assert_eq!(bay.jacks.len(), 2);
        assert_eq!(bay.jack_count(), 6);
        for edges in bay.edges {
            assert_eq!(edges[0].unwrap().signal, signal(12, true));
            assert_eq!(edges[0].unwrap().position.y, 106.0);
            assert_eq!(edges[1].unwrap().signal, signal(9, true));
            assert_eq!(edges[1].unwrap().position.y, 394.0);
        }
    }

    #[test]
    fn arc_length_uses_fixed_distances_and_respects_direction() {
        let from = pos2(20.0, 80.0);
        let to = pos2(110.0, 360.0);
        let points = [from, pos2(110.0, 80.0), pos2(20.0, 360.0), to];
        let path = CablePath::new(points);
        assert!(path.length() > from.distance(to));
        assert_eq!(path.at(0.0), from);
        assert_eq!(path.at(path.length()), to);
        let mut reversed = points;
        reversed.reverse();
        let reversed = CablePath::new(reversed);
        let step = DOT_SPEED as f32 * INTERVAL.as_secs_f32();
        for distance in [4.0, 26.0, 90.0, 252.0] {
            assert!((path.at(distance).distance(path.at(distance + step)) - step).abs() < 0.2);
            assert!(
                path.at(distance)
                    .distance(reversed.at(reversed.length() - distance))
                    < 0.02
            );
        }
    }

    #[test]
    fn effect_rails_connect_card_edges_and_clip_when_the_rack_scrolls() {
        let mut effects = EffectLayout {
            clip: Some(Rect::from_min_max(pos2(0.0, 100.0), pos2(300.0, 380.0))),
            cards: [103.0, 213.0, 323.0]
                .map(|top| Rect::from_min_size(pos2(8.0, top), vec2(280.0, 90.0)))
                .to_vec(),
        };
        assert_eq!(
            effects.gaps(40.0).collect::<Vec<_>>(),
            [(0, 40.0..103.0), (1, 193.0..213.0), (2, 303.0..323.0)]
        );
        for card in &mut effects.cards {
            *card = card.translate(vec2(0.0, -98.0));
        }
        assert_eq!(
            effects.gaps(40.0).collect::<Vec<_>>(),
            [(0, 40.0..100.0), (1, 100.0..115.0), (2, 205.0..225.0)]
        );
    }

    #[test]
    fn dot_transition_reverses_from_current_opacity_and_takes_300_ms() {
        let mut dots = Fade::default();
        assert_eq!(dots.opacity(0.0, true), 0.0);
        assert_eq!(dots.opacity(0.15, false), 0.5);
        assert_eq!(dots.opacity(0.30, true), 0.25);
        assert!(dots.opacity(0.57, true) < 1.0);
        assert_eq!(dots.opacity(0.60, true), 1.0);
        assert_eq!(dots.opacity(0.60, false), 1.0);
        assert!(dots.opacity(0.87, false) > 0.0);
        assert_eq!(dots.opacity(0.90, false), 0.0);
    }

    #[test]
    fn reduced_mode_fades_cable_colors_and_stops_repainting_when_settled() {
        let mut cables = Cables::default();
        let mut frame = |time, signal| {
            cables.begin(time, Animation::Reduced);
            let style = cables.style(CableId::Jack(true, 0), signal, SEND);
            (style.start, style.end, cables.finish())
        };
        let muted = Signal::default();
        let loud = signal(SEGMENTS, true);
        let quiet = signal(0, false);
        assert_eq!(frame(0.0, muted), (DORMANT, DORMANT, None));
        assert_eq!(frame(0.1, loud), (DORMANT, DORMANT, Some(INTERVAL)));
        let half = frame(0.25, loud);
        let full = frame(0.4, loud);
        assert!(full.0.g() < full.1.g());
        assert_eq!(half.1, DORMANT.lerp_to_gamma(full.1, 0.5));
        assert_eq!(full.2, None);
        assert_eq!(frame(0.5, quiet).1, full.1);
        let falling = frame(0.53, quiet);
        assert!(falling.1.g() < full.1.g());
        assert_eq!(frame(0.53, loud), falling);
        assert_eq!(frame(0.83, loud), full);
        assert_eq!(frame(1.0, muted).1, full.1);
        assert_eq!(frame(1.15, muted), half);
        assert_eq!(frame(1.3, muted), (DORMANT, DORMANT, None));
    }

    #[test]
    fn effect_return_dots_fade_when_animation_is_reduced_or_the_effect_is_bypassed() {
        let ctx = eframe::egui::Context::default();
        let frame = |bay: &mut Patchbay, time, animation, processing| {
            let mut repaint = None;
            let output = ctx.run(
                eframe::egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0))),
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| {
                    eframe::egui::CentralPanel::default().show(ctx, |ui| {
                        bay.clear();
                        bay.reserve_hub(ui);
                        bay.effect_viewport(ui.clip_rect());
                        bay.effect_card(Rect::from_min_size(pos2(20.0, 170.0), vec2(560.0, 56.0)));
                        repaint = bay.paint(
                            ui,
                            animation,
                            BusSignals {
                                returned: signal(12, true),
                                processing,
                                ..Default::default()
                            },
                        );
                    });
                },
            );
            let dot = output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    eframe::egui::Shape::Circle(circle) if circle.radius == 1.9 => {
                        Some(circle.fill)
                    }
                    _ => None,
                });
            (repaint, dot)
        };

        let mut bay = Patchbay::default();
        let full = Some(Theme::TEXT_PRIMARY);
        let half = Some(Theme::TEXT_PRIMARY.gamma_multiply(0.5));
        assert_eq!(frame(&mut bay, 0.0, Animation::Reduced, true), (None, None));
        assert_eq!(
            frame(&mut bay, 0.1, Animation::Rich, true),
            (Some(INTERVAL), None)
        );
        assert_eq!(
            frame(&mut bay, 0.25, Animation::Rich, true),
            (Some(INTERVAL), half)
        );
        assert_eq!(
            frame(&mut bay, 0.4, Animation::Rich, true),
            (Some(INTERVAL), full)
        );
        assert!(!bay.cables.paths.contains_key(&CableId::EffectGap(0, false)));
        let returned = &bay.cables.paths[&CableId::EffectGap(0, true)].path;
        assert!(returned.points[0].y > returned.points[3].y);
        assert_eq!(
            returned.points[3].y,
            bay.hub.as_ref().unwrap().plate.bottom() + 1.0
        );
        assert_eq!(
            frame(&mut bay, 0.5, Animation::Reduced, true),
            (Some(INTERVAL), full)
        );
        assert_eq!(
            frame(&mut bay, 0.65, Animation::Reduced, true),
            (Some(INTERVAL), half)
        );
        assert_eq!(frame(&mut bay, 0.8, Animation::Reduced, true), (None, None));
        assert_eq!(
            frame(&mut bay, 1.0, Animation::Rich, true),
            (Some(INTERVAL), None)
        );
        assert_eq!(
            frame(&mut bay, 1.3, Animation::Rich, true),
            (Some(INTERVAL), full)
        );
        assert_eq!(
            frame(&mut bay, 1.4, Animation::Rich, false),
            (Some(INTERVAL), full)
        );
        assert_eq!(
            frame(&mut bay, 1.55, Animation::Rich, false),
            (Some(INTERVAL), half)
        );
        assert_eq!(frame(&mut bay, 1.7, Animation::Rich, false), (None, None));
        assert!(bay.cables.paths.is_empty());
    }

    #[test]
    fn mute_solo_and_master_gate_only_the_affected_routes() {
        let mut settings = TrackSettings::default();
        assert!(Jack::passes(true, &settings, false, true));
        assert!(!Jack::passes(true, &settings, true, true));
        assert!(Jack::passes(false, &settings, true, true));
        settings.solo = true;
        assert!(Jack::passes(true, &settings, true, false));
        assert!(!Jack::passes(false, &settings, true, false));
        settings.mute = true;
        assert!(!Jack::passes(true, &settings, true, true));
        settings.mute = false;
        settings.gain = 0.0;
        assert!(!Jack::passes(false, &settings, false, true));
    }
}
