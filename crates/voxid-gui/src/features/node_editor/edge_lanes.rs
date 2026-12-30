//! Lane routing of edges that run from left to right (root ADR 0297).

use super::geometry::{BezierQuad, RectF32, horizontal_tangent_quad, quad_intersects_rect};

/// Width of the bend that changes the height of a line.
const BEND_WIDTH_PX: f32 = 64.0;
/// Narrower gaps between the two cards use the detour of ADR 0127.
const MIN_GAP_PX: f32 = 32.0;
/// Distances from a card at which a line may pass above or below it.
const LANE_DISTANCES_PX: [f32; 4] = [16.0, 24.0, 32.0, 40.0];
const RUN_MARGIN_PX: f32 = 8.0;
const BEND_MARGIN_PX: f32 = 4.0;
const RUN_SEPARATION_PX: f32 = 8.0;
/// Absorbs `f32` rounding when a line touches a margin exactly.
const SLACK_PX: f32 = 0.01;

/// Where a line starts and ends, in canvas px.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EdgeEnds {
    pub(crate) start: (f32, f32),
    pub(crate) end: (f32, f32),
    /// Right side of the card that the line leaves.
    pub(crate) from_right: f32,
    /// Left side of the card that the line enters.
    pub(crate) to_left: f32,
}

/// A horizontal part of a line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EdgeRun {
    x0: f32,
    x1: f32,
    y: f32,
}

/// The horizontal parts of `segments`.
pub(crate) fn edge_runs(segments: &[BezierQuad]) -> impl Iterator<Item = EdgeRun> + '_ {
    segments
        .iter()
        .filter(|(p0, p1, p2, p3)| p0.1 == p1.1 && p0.1 == p2.1 && p0.1 == p3.1)
        .map(|(p0, _, _, p3)| EdgeRun {
            x0: p0.0,
            x1: p3.0,
            y: p0.1,
        })
}

/// Joins both ports with up to three horizontal parts that stay clear of `cards`, which holds
/// every card except the two at the ends. Heights that run along a part in `taken` come last.
///
/// Returns `None` when the target is not far enough to the right or no height is free.
pub(crate) fn edge_lane_segments(
    ends: EdgeEnds,
    cards: &[RectF32],
    taken: &[EdgeRun],
    scale: f32,
) -> Option<Vec<BezierQuad>> {
    if ends.to_left - ends.from_right < (MIN_GAP_PX - SLACK_PX) * scale {
        return None;
    }
    let cards: Vec<RectF32> = cards
        .iter()
        .copied()
        .filter(|&(x, _, w, _)| x < ends.end.0 && x + w > ends.start.0)
        .collect();

    let mut along_another = None;
    for height in lane_heights(ends, &cards, scale) {
        let Some(segments) = lane_at(ends, height, &cards, scale) else {
            continue;
        };
        if !edge_runs(&segments).any(|run| taken.iter().any(|other| runs_along(run, *other, scale)))
        {
            return Some(segments);
        }
        along_another.get_or_insert(segments);
    }
    along_another
}

/// Heights to try, in order: the outgoing port, the incoming port, then beside the cards between.
fn lane_heights(ends: EdgeEnds, cards: &[RectF32], scale: f32) -> impl Iterator<Item = f32> {
    let (from_y, to_y) = (ends.start.1, ends.end.1);
    let mut beside: Vec<(i64, f32)> = cards
        .iter()
        .filter(|&&(x, _, w, _)| x < ends.to_left && x + w > ends.from_right)
        .flat_map(|&(_, y, _, h)| {
            LANE_DISTANCES_PX
                .into_iter()
                .flat_map(move |distance| [y - distance * scale, y + h + distance * scale])
        })
        .map(|height| {
            // Rounded, so that heights with the same travel tie at every zoom.
            let travel = ((from_y - height).abs() + (to_y - height).abs()) / scale;
            ((travel * 16.0).round() as i64, height)
        })
        .collect();
    beside.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    [from_y, to_y]
        .into_iter()
        .chain(beside.into_iter().map(|(_, height)| height))
}

/// Builds the line whose middle part is at `height`, or `None` when a card is in the way.
fn lane_at(ends: EdgeEnds, height: f32, cards: &[RectF32], scale: f32) -> Option<Vec<BezierQuad>> {
    let EdgeEnds { start, end, .. } = ends;
    let width = (BEND_WIDTH_PX * scale).min(ends.to_left - ends.from_right);
    let slack = SLACK_PX * scale;
    let margin = BEND_MARGIN_PX * scale;
    let pad = margin - slack;
    let hits = |bend: BezierQuad| -> Vec<RectF32> {
        let padded = |(x, y, w, h)| (x - pad, y - pad, w + 2.0 * pad, h + 2.0 * pad);
        cards
            .iter()
            .copied()
            .filter(|&card| quad_intersects_rect(bend, padded(card)))
            .collect()
    };

    let mut segments = Vec::with_capacity(5);
    let mut at = start;
    if height != start.1 {
        let bend = first_clear_bend(
            ends.from_right,
            cards.len() + 1,
            |x| {
                (x + width <= ends.to_left + slack)
                    .then(|| bend_between((x, start.1), (x + width, height)))
            },
            |bend| {
                let rights = hits(bend).into_iter().map(|card| card.0 + card.2 + margin);
                rights.reduce(f32::max)
            },
        )?;
        segments.extend(run_between(at, bend.0));
        segments.push(bend);
        at = bend.3;
    }
    if height != end.1 {
        let earliest = at.0.max(ends.from_right);
        let bend = first_clear_bend(
            ends.to_left,
            cards.len() + 1,
            |x| {
                (x - width >= earliest - slack)
                    .then(|| bend_between(((x - width).max(earliest), height), (x, end.1)))
            },
            |bend| {
                hits(bend)
                    .into_iter()
                    .map(|card| card.0 - margin)
                    .reduce(f32::min)
            },
        )?;
        segments.extend(run_between(at, bend.0));
        segments.push(bend);
        at = bend.3;
    }
    segments.extend(run_between(at, end));

    let clear = edge_runs(&segments).all(|run| {
        let pad = RUN_MARGIN_PX * scale - slack;
        cards.iter().all(|&(x, y, w, h)| {
            run.x1 <= x || run.x0 >= x + w || run.y <= y - pad || run.y >= y + h + pad
        })
    });
    clear.then_some(segments)
}

/// Moves a bend from `x` to the position that `next_x` asks for until no card is in the way.
fn first_clear_bend(
    mut x: f32,
    tries: usize,
    bend_at: impl Fn(f32) -> Option<BezierQuad>,
    next_x: impl Fn(BezierQuad) -> Option<f32>,
) -> Option<BezierQuad> {
    for _ in 0..tries {
        let bend = bend_at(x)?;
        match next_x(bend) {
            Some(next) => x = next,
            None => return Some(bend),
        }
    }
    None
}

fn bend_between(from: (f32, f32), to: (f32, f32)) -> BezierQuad {
    horizontal_tangent_quad(from, to, true, true, 0.0)
}

/// A horizontal part, unless both points are the same.
fn run_between(from: (f32, f32), to: (f32, f32)) -> Option<BezierQuad> {
    let third = (to.0 - from.0) / 3.0;
    (from != to).then_some((from, (from.0 + third, from.1), (to.0 - third, to.1), to))
}

fn runs_along(a: EdgeRun, b: EdgeRun, scale: f32) -> bool {
    let slack = SLACK_PX * scale;
    (a.y - b.y).abs() < RUN_SEPARATION_PX * scale - slack && a.x0.max(b.x0) + slack < a.x1.min(b.x1)
}
