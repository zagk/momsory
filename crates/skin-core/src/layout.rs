//! Anchor layout: adapts element rects when a parent (a container or the skin
//! root) changes size. Rects in the skin JSON are authored for the parent's
//! current size; when that parent is resized, children re-flow according to
//! their [`Anchor`] edges.

use crate::model::{Anchor, Element, Skin, Size};

/// Computes a child's rect after its parent changes from `from` to `to` size.
pub fn anchored_rect(
    rect: [f32; 4],
    anchor: &Anchor,
    from: (f32, f32),
    to: (f32, f32),
) -> [f32; 4] {
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let [x, y, w, h] = rect;

    let (nx, nw) = if anchor.left() && anchor.right() {
        (x, (w + dx).max(1.0))
    } else if anchor.right() {
        (x + dx, w)
    } else if !anchor.left() {
        // Neither edge anchored: stay centered horizontally.
        (x + dx / 2.0, w)
    } else {
        (x, w)
    };

    let (ny, nh) = if anchor.top() && anchor.bottom() {
        (y, (h + dy).max(1.0))
    } else if anchor.bottom() {
        (y + dy, h)
    } else if !anchor.top() {
        // Neither edge anchored: stay centered vertically.
        (y + dy / 2.0, h)
    } else {
        (y, h)
    };

    [nx, ny, nw, nh]
}

/// Re-flows `children` when their parent's size changes from `from` to `to`.
/// Nested containers whose rect size changes re-flow their own children too.
pub fn resize_children(children: &mut [Element], from: (f32, f32), to: (f32, f32)) {
    if from == to {
        return;
    }
    for child in children.iter_mut() {
        let old_rect = child.rect();
        let new_rect = anchored_rect(old_rect, child.anchor(), from, to);
        child.set_rect(new_rect);
        if let Some(grand_children) = child.children_mut() {
            let old_size = (old_rect[2], old_rect[3]);
            let new_size = (new_rect[2], new_rect[3]);
            resize_children(grand_children, old_size, new_size);
        }
    }
}

/// Resizes the skin root to `width` x `height`: top-level elements re-flow by
/// their anchors and `skin.size` is updated. Used by `skin preview --size` and
/// by tools that let the root size change interactively.
pub fn resize_skin(skin: &mut Skin, width: f32, height: f32) {
    let from = (skin.size.width, skin.size.height);
    let to = (width.max(1.0), height.max(1.0));
    resize_children(&mut skin.elements, from, to);
    skin.size = Size {
        width: to.0,
        height: to.1,
    };
}
