//! Animated pictures: which frame is on screen, and when the next one is due.

use zgui_geom::{Device, DevicePx, Point, Rect};
use zgui_layout::fragment::diff::pixels;

use crate::window::Window;

/// How far past a frame's boundary the wake lands, so that it shows the new one.
const PLAY_SLACK: std::time::Duration = std::time::Duration::from_millis(2);

impl Window {
    /// Moves every animated picture on screen to the frame this moment calls for.
    pub(super) fn play_images(&mut self, at: zgui_vocab::Timestamp) {
        if self.occluded || self.starved {
            return;
        }
        let size = self.surface.size();
        let viewport = Rect::new(
            Point::new(DevicePx(0.0), DevicePx(0.0)),
            zgui_geom::Size::new(DevicePx(size.width.0), DevicePx(size.height.0)),
        );
        let Self {
            images,
            text_images,
            content,
            layout,
            scene,
            ..
        } = self;
        let layout = layout.borrow();
        let resolve = |id| scene.spatial.resolve(id);
        // The part of a node's ink that reaches the surface, one rectangle per fragment.
        let shown = |node| {
            let scene = &*scene;
            let layout = &*layout;
            let resolve = &resolve;
            layout
                .boxes_of(node)
                .iter()
                .flat_map(|key| layout.fragments_of_box(*key))
                .filter_map(move |frag| {
                    let fragment = layout.fragment(*frag)?;
                    let ink = fragment.on_device_in(fragment.ink, &scene.spatial);
                    let admitted = scene.clips.bounds_placed(fragment.clip, resolve);
                    ink.intersection(admitted)?
                        .intersection(viewport)
                        .filter(|rect| !rect.is_empty())
                })
        };
        let mut changed = Vec::new();
        let filled = text_images.play(
            at.since_origin(),
            content,
            |node| shown(node).next().is_some(),
            &mut changed,
        );
        let next = images.play(
            at.since_origin(),
            content,
            |node| shown(node).next().is_some(),
            &mut changed,
        );
        let rects: Vec<Rect<DevicePx, Device>> = changed.into_iter().flat_map(shown).collect();
        drop(layout);
        for rect in rects {
            self.damage.absorb(pixels(rect));
        }
        self.play_after = next
            .into_iter()
            .chain(filled)
            .min()
            .map(|after| after + PLAY_SLACK);
    }
}
