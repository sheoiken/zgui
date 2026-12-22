//! Pictures that fill text: the `text-fill-src` attribute names one, as `src`
//! does for an `image`, and the letters of that element are painted with it.
//! Animated pictures play on the clock every animation shares.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rustc_hash::FxHashMap;
use zgui_dom::NodeKey;
use zgui_dom::host::ReplacedId;
use zgui_paint::ContentCache;
use zgui_scene::Bitmap;

/// The attribute naming the picture.
pub(crate) const ATTRIBUTE: &str = "text-fill-src";

/// The long edge a picture is decoded to. It only ever covers a line of text.
const LONG_EDGE: u32 = 512;

/// Ids are unique across windows, because a rasteriser caches texels by them.
static NEXT_ID: AtomicU64 = AtomicU64::new(1 << 48);

type Queue<K, V> = Rc<RefCell<Vec<(K, V)>>>;
type Decoded = Result<Vec<zgui_image::Frame>, zgui_image::DecodeError>;

/// One decoded source, shared by the nodes that name it.
struct Picture {
    /// The frames, each with its own bitmap id; empty until the decode lands.
    frames: Vec<zgui_image::Frame>,
    ids: Vec<u64>,
}

struct Filled {
    source: String,
    /// The frame attached, if any.
    shown: Option<usize>,
}

pub(crate) struct TextImages {
    pictures: FxHashMap<String, Picture>,
    nodes: FxHashMap<NodeKey, Filled>,
    /// Nodes whose fill was taken away, to be told to the content cache.
    dropped: Vec<NodeKey>,
    pending: Queue<NodeKey, Option<String>>,
    completed: Queue<String, Decoded>,
}

impl TextImages {
    pub(crate) fn new() -> Self {
        Self {
            pictures: FxHashMap::default(),
            nodes: FxHashMap::default(),
            dropped: Vec::new(),
            pending: Rc::default(),
            completed: Rc::default(),
        }
    }

    /// The queue the attribute hook writes into.
    pub(crate) fn source_queue(&self) -> Queue<NodeKey, Option<String>> {
        Rc::clone(&self.pending)
    }

    /// Takes in attribute writes and finished decodes.
    pub(crate) fn settle(&mut self) {
        let pending = std::mem::take(&mut *self.pending.borrow_mut());
        for (node, source) in pending {
            let Some(source) = source else {
                if self.nodes.remove(&node).is_some() {
                    self.dropped.push(node);
                }
                continue;
            };
            if !self.pictures.contains_key(&source) {
                self.pictures.insert(
                    source.clone(),
                    Picture {
                        frames: Vec::new(),
                        ids: Vec::new(),
                    },
                );
                decode(source.clone(), Rc::clone(&self.completed));
            }
            self.nodes.insert(
                node,
                Filled {
                    source,
                    shown: None,
                },
            );
        }
        let completed = std::mem::take(&mut *self.completed.borrow_mut());
        for (source, decoded) in completed {
            let Some(picture) = self.pictures.get_mut(&source) else {
                continue;
            };
            match decoded {
                Ok(frames) => {
                    picture.ids = frames
                        .iter()
                        .map(|_| NEXT_ID.fetch_add(1, Ordering::Relaxed))
                        .collect();
                    picture.frames = frames;
                }
                Err(error) => {
                    tracing::warn!(target: "zgui::images", source, "a text fill failed to decode: {error}");
                }
            }
        }
    }

    /// Attaches the frame each node should show now, and returns how long
    /// until one on screen changes.
    pub(crate) fn play(
        &mut self,
        now: Duration,
        content: &mut ContentCache,
        visible: impl Fn(NodeKey) -> bool,
        changed: &mut Vec<NodeKey>,
    ) -> Option<Duration> {
        for node in self.dropped.drain(..) {
            content.set_text_image(ReplacedId::new(node), None);
            changed.push(node);
        }
        let mut next: Option<Duration> = None;
        for (&node, filled) in &mut self.nodes {
            let Some(picture) = self.pictures.get(&filled.source) else {
                continue;
            };
            if picture.frames.is_empty() {
                continue;
            }
            let playing = crate::images::frame_at(&picture.frames, now);
            let on_screen = visible(node);
            if let Some((_, left)) = playing
                && on_screen
            {
                next = Some(next.map_or(left, |next| next.min(left)));
            }
            let index = playing.map_or(0, |(index, _)| index);
            // Off screen, only the first attach: it is there when scrolled to.
            if filled.shown == Some(index) || (filled.shown.is_some() && !on_screen) {
                continue;
            }
            filled.shown = Some(index);
            let frame = &picture.frames[index].picture;
            content.set_text_image(
                ReplacedId::new(node),
                Some(Bitmap {
                    texels: Arc::clone(&frame.texels),
                    width: frame.size.width,
                    height: frame.size.height,
                    id: picture.ids[index],
                }),
            );
            changed.push(node);
        }
        next
    }

    /// Forgets the nodes that are gone, and the pictures nothing names.
    pub(crate) fn retain(&mut self, live: impl Fn(NodeKey) -> bool, content: &mut ContentCache) {
        self.nodes.retain(|&node, _| {
            let keep = live(node);
            if !keep {
                content.set_text_image(ReplacedId::new(node), None);
            }
            keep
        });
        let nodes = &self.nodes;
        self.pictures
            .retain(|source, _| nodes.values().any(|filled| &filled.source == source));
    }
}

/// Reads and decodes `source` off the UI thread.
fn decode(source: String, completed: Queue<String, Decoded>) {
    let registered = source
        .starts_with("zgui-bytes:")
        .then(|| zgui_image::bytes_for_url(&source));
    let path = source.clone();
    let work = zgui_reactive::blocking(move || {
        let bytes = match registered {
            Some(Some(bytes)) => bytes.to_vec(),
            Some(None) => return Err(zgui_image::DecodeError::Empty),
            None => std::fs::read(&path)?,
        };
        let limits = zgui_image::Limits {
            max_dimension: LONG_EDGE,
        };
        let frames = zgui_image::decode_frames(&bytes, LONG_EDGE, limits)?;
        if !frames.is_empty() {
            return Ok(frames);
        }
        let picture = zgui_image::decode_scaled(&bytes, LONG_EDGE, limits)?;
        Ok(vec![zgui_image::Frame {
            picture,
            delay: Duration::ZERO,
        }])
    });
    zgui_reactive::spawn_local(async move {
        let decoded = work.await;
        completed.borrow_mut().push((source, decoded));
    });
}
