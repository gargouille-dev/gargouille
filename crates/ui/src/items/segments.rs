//! A bar made of segments, one a step: how far a plan is ([`PlanBar`](crate::PlanBar)), or a
//! stack of changes ([`StackBar`](crate::StackBar)).

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::{App, ElementId, Hsla, Role, SharedString, TestSupportExt as _, div};

use crate::tokens::{Radius, Space};

/// The colour of a segment that says nothing yet: seen on a card and on a hovered row alike,
/// light and dark.
pub(super) fn rest(cx: &App) -> Hsla {
    cx.theme().muted_foreground.opacity(0.3)
}

/// The bar `id`, one segment of each of `colors`, in order, `done` of them over: a progress
/// indicator named `label`, which says in words what the colours do. Past `most` segments, those
/// next to each other of one colour join, each run as wide as its share: the gaps between them
/// would take as much room as they do. As wide as its place.
pub(super) fn bar(
    id: ElementId,
    label: SharedString,
    done: usize,
    colors: &[Hsla],
    most: usize,
    cx: &App,
) -> impl IntoElement + Styled + use<> {
    let radius = Radius::Sm.get(cx);
    let total = colors.len();
    let joined = total > most;
    let pieces = pieces(colors, most);
    let last = pieces.len().saturating_sub(1);
    div()
        .id(id)
        .test_support()
        .role(Role::ProgressIndicator)
        .aria_label(label)
        .aria_numeric_value(f64::from(share(done, total) * 100.))
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(100.)
        .w_full()
        .min_w_0()
        .h(Space::Xs)
        .flex()
        .when(!joined, |bar| bar.gap(Space::Xxs))
        .children(pieces.into_iter().enumerate().map(|(index, (color, count))| {
            div()
                .h_full()
                .min_w_0()
                .map(|piece| {
                    if joined {
                        // One bar, rounded at its two ends only.
                        piece
                            .w(gpui_kit::relative(share(count, total)))
                            .when(index == 0, |piece| piece.rounded_l(radius))
                            .when(index == last, |piece| piece.rounded_r(radius))
                    } else {
                        piece.flex_1().rounded(radius)
                    }
                })
                .bg(color)
        }))
}

/// The pieces of a bar of `segments`: what each says and how many it stands for. One a segment,
/// or, past `most`, one a run of segments that say the same.
fn pieces<T: Copy + PartialEq>(segments: &[T], most: usize) -> Vec<(T, usize)> {
    if segments.len() <= most {
        return segments.iter().map(|segment| (*segment, 1)).collect();
    }
    segments
        .chunk_by(|one, next| one == next)
        .map(|run| (run[0], run.len()))
        .collect()
}

/// `part` of `whole`, from 0 to 1.
#[expect(clippy::cast_precision_loss, reason = "a plan or a stack is short")]
fn share(part: usize, whole: usize) -> f32 {
    part as f32 / whole.max(1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_has_a_piece_a_segment_and_a_long_ones_pieces_join() {
        assert_eq!(pieces(&['d', 'd', 'n'], 24), [('d', 1), ('d', 1), ('n', 1)]);
        let long = ["d".repeat(30), "n".to_owned(), "t".repeat(9)].concat();
        let long: Vec<char> = long.chars().collect();
        assert_eq!(pieces(&long, 24), [('d', 30), ('n', 1), ('t', 9)]);
    }
}
