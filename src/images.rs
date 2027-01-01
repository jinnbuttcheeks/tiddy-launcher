//! Background image decoding and a texture cache.
//!
//! Nothing here runs before the first frame. The first request for a path
//! queues it for a worker thread and returns `None`; the texture appears on a
//! later frame once it has been decoded and scaled down.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};

const WORKERS: usize = 4;

/// The sizes icons are kept at, in pixels: the smaller one is enough until a
/// display shows more than two pixels for a point, and takes a quarter of
/// the graphics memory.
const ICON: u32 = 128;
const LARGE_ICON: u32 = 256;

/// How many bytes of textures are handed to the graphics card in one frame.
/// What is on its way there takes memory of its own, which the driver keeps.
const AT_ONCE: usize = 4 * 1024 * 1024;

/// How many bytes of textures are kept. Well over what one screen of the
/// panel shows; past it, the pictures not drawn for longest go first.
const KEEP: usize = 96 * 1024 * 1024;

/// What a worker should load.
enum Job {
    /// Decode a picture file, scaled to at most this many pixels on its longer side.
    File(PathBuf, u32),
    /// Get the Windows icon for a shortcut or program, caching it in this
    /// folder, scaled to at most this many pixels.
    Icon(PathBuf, PathBuf, u32),
}

/// The jobs waiting for a worker.
#[derive(Default)]
struct Queue {
    jobs: Mutex<Waiting>,
    added: Condvar,
}

#[derive(Default)]
struct Waiting {
    jobs: Vec<Job>,
    /// No more will come.
    closed: bool,
}

impl Queue {
    fn add(&self, job: Job) {
        if let Ok(mut waiting) = self.jobs.lock() {
            waiting.jobs.push(job);
            self.added.notify_one();
        }
    }

    /// The job added last: after a quick scroll that is a picture on the
    /// screen now, and not one that went past. Waits for one, and gives
    /// `None` once the queue is closed.
    fn take(&self) -> Option<Job> {
        let mut waiting = self.jobs.lock().ok()?;
        loop {
            if waiting.closed {
                return None;
            }
            if let Some(job) = waiting.jobs.pop() {
                return Some(job);
            }
            waiting = self.added.wait(waiting).ok()?;
        }
    }

    fn close(&self) {
        if let Ok(mut waiting) = self.jobs.lock() {
            waiting.closed = true;
            self.added.notify_all();
        }
    }
}

struct Done {
    path: PathBuf,
    size: u32,
    /// The picture and its colour, unless it could not be read.
    image: Option<(ColorImage, [u8; 3])>,
}

enum State {
    Pending,
    /// The texture and the picture's average colour.
    Ready(TextureHandle, [u8; 3]),
    Failed,
}

/// One picture at one size.
struct Slot {
    /// The most pixels asked for on its longer side.
    size: u32,
    state: State,
    /// The frame it was last asked for in.
    used: u64,
}

impl Slot {
    fn bytes(&self) -> usize {
        match &self.state {
            State::Ready(texture, _) => texture.byte_size(),
            _ => 0,
        }
    }
}

/// Decodes images off the interface thread and keeps their textures.
pub struct Images {
    /// Nearly always one size of each picture.
    slots: HashMap<PathBuf, Vec<Slot>>,
    queue: Option<Arc<Queue>>,
    done_tx: Sender<Done>,
    done_rx: Receiver<Done>,
}

impl Default for Images {
    fn default() -> Self {
        let (done_tx, done_rx) = channel();
        Self {
            slots: HashMap::new(),
            queue: None,
            done_tx,
            done_rx,
        }
    }
}

impl Drop for Images {
    fn drop(&mut self) {
        if let Some(queue) = &self.queue {
            queue.close();
        }
    }
}

impl Images {
    /// Returns the texture for `path`, scaled so its longer side is at most
    /// `max_px`. Returns `None` until the image has been decoded; if it is
    /// there at a smaller size, that stands in meanwhile.
    pub fn get(&mut self, ctx: &Context, path: &Path, max_px: u32) -> Option<TextureHandle> {
        self.find(ctx, path, max_px, || Job::File(path.to_owned(), max_px))
    }

    /// Returns the icon for `source`, a shortcut or program. A `.png` source
    /// is used as the icon itself. Extracted icons are cached in `cache_dir`.
    pub fn icon(
        &mut self,
        ctx: &Context,
        source: &Path,
        cache_dir: &Path,
    ) -> Option<TextureHandle> {
        let size = icon_size(ctx.pixels_per_point());
        if source
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        {
            return self.get(ctx, source, size);
        }
        self.find(ctx, source, size, || {
            Job::Icon(source.to_owned(), cache_dir.to_owned(), size)
        })
    }

    fn find(
        &mut self,
        ctx: &Context,
        path: &Path,
        size: u32,
        job: impl FnOnce() -> Job,
    ) -> Option<TextureHandle> {
        self.collect(ctx);
        let frame = ctx.cumulative_frame_nr();
        if let Some(slots) = self.slots.get_mut(path) {
            let mut stand_in = None;
            for slot in slots {
                let texture = match &slot.state {
                    State::Ready(texture, _) => Some(texture.clone()),
                    State::Pending | State::Failed => None,
                };
                if slot.size >= size {
                    slot.used = frame;
                    return texture.or(stand_in);
                }
                if texture.is_some() {
                    slot.used = frame;
                    stand_in = texture;
                }
            }
            self.ask(ctx, path, size, frame, job());
            return stand_in;
        }
        self.ask(ctx, path, size, frame, job());
        None
    }

    fn ask(&mut self, ctx: &Context, path: &Path, size: u32, frame: u64, job: Job) {
        let slots = self.slots.entry(path.to_owned()).or_default();
        slots.push(Slot {
            size,
            state: State::Pending,
            used: frame,
        });
        slots.sort_by_key(|slot| slot.size);
        self.queue
            .get_or_insert_with(|| spawn_workers(ctx, &self.done_tx))
            .add(job);
    }

    /// The average colour of the picture at `path`, once it has been decoded.
    pub fn average(&self, path: &Path) -> Option<[u8; 3]> {
        self.slots.get(path)?.iter().rev().find_map(|slot| match slot.state {
            State::Ready(_, average) => Some(average),
            _ => None,
        })
    }

    /// Lets go of every decoded picture, which frees the graphics memory
    /// they hold. They are decoded again when next drawn. Pictures still
    /// being decoded are kept, so their results have somewhere to go.
    pub fn forget(&mut self) {
        self.keep(|slot| matches!(slot.state, State::Pending));
    }

    /// True when no image is still being decoded.
    pub fn idle(&self) -> bool {
        !self
            .slots
            .values()
            .flatten()
            .any(|slot| matches!(slot.state, State::Pending))
    }

    /// How many bytes of textures are held.
    pub fn bytes(&self) -> usize {
        self.slots.values().flatten().map(Slot::bytes).sum()
    }

    fn keep(&mut self, wanted: impl Fn(&Slot) -> bool) {
        self.slots.retain(|_, slots| {
            slots.retain(|slot| wanted(slot));
            !slots.is_empty()
        });
    }

    fn collect(&mut self, ctx: &Context) {
        let mut added = false;
        let mut sent = 0;
        while sent < AT_ONCE
            && let Ok(Done { path, size, image }) = self.done_rx.try_recv()
        {
            sent += image.as_ref().map_or(0, |(image, _)| image.pixels().len() * 4);
            let Some(slot) = self
                .slots
                .get_mut(&path)
                .and_then(|slots| slots.iter_mut().find(|slot| slot.size == size))
            else {
                continue;
            };
            slot.state = match image {
                Some((image, average)) => State::Ready(
                    ctx.load_texture(path.to_string_lossy(), image, TextureOptions::LINEAR),
                    average,
                ),
                None => State::Failed,
            };
            added = true;
        }
        if sent >= AT_ONCE {
            // The rest in the next frame.
            ctx.request_repaint();
        }
        if added {
            self.make_room(ctx.cumulative_frame_nr());
        }
    }

    /// Lets go of the pictures not drawn for longest while more than
    /// [`KEEP`] bytes are held. What this frame or the one before drew stays.
    fn make_room(&mut self, frame: u64) {
        let mut held = self.bytes();
        if held <= KEEP {
            return;
        }
        let mut old: Vec<(u64, usize)> = self
            .slots
            .values()
            .flatten()
            .filter(|slot| slot.used + 1 < frame && slot.bytes() > 0)
            .map(|slot| (slot.used, slot.bytes()))
            .collect();
        old.sort_unstable();
        let mut before = None;
        for (used, bytes) in old {
            if held <= KEEP {
                break;
            }
            held -= bytes;
            before = Some(used);
        }
        if let Some(before) = before {
            self.keep(|slot| slot.used > before || !matches!(slot.state, State::Ready(..)));
        }
    }
}

/// The size icons are kept at on a display with this many pixels to a point.
/// They are drawn at about 64 points at most.
fn icon_size(pixels_per_point: f32) -> u32 {
    if pixels_per_point <= 2.0 { ICON } else { LARGE_ICON }
}

fn spawn_workers(ctx: &Context, done: &Sender<Done>) -> Arc<Queue> {
    let queue = Arc::new(Queue::default());
    for _ in 0..WORKERS {
        let queue = Arc::clone(&queue);
        let done = done.clone();
        let ctx = ctx.clone();
        crate::quiet::spawn("tiddy-pictures", move || {
            while let Some(job) = queue.take() {
                let (path, size, image) = match job {
                    Job::File(path, size) => {
                        let image = decode(&path, size);
                        (path, size, image)
                    }
                    Job::Icon(source, cache_dir, size) => {
                        let image = icon_image(&source, &cache_dir, size, crate::apps::icon_png);
                        (source, size, image)
                    }
                };
                if done.send(Done { path, size, image }).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
    }
    queue
}

/// The picture of `source`'s icon, which `extract` keeps in `cache_dir`. A
/// kept one that is damaged is thrown away and made once more.
fn icon_image(
    source: &Path,
    cache_dir: &Path,
    size: u32,
    extract: impl Fn(&Path, &Path) -> Option<PathBuf>,
) -> Option<(ColorImage, [u8; 3])> {
    let kept = extract(source, cache_dir)?;
    if let Some(image) = decode(&kept, size) {
        return Some(image);
    }
    // Only ever a file of the cache, never the owner's own picture.
    if !kept.starts_with(cache_dir) || std::fs::remove_file(&kept).is_err() {
        return None;
    }
    decode(&extract(source, cache_dir)?, size)
}

fn decode(path: &Path, max_px: u32) -> Option<(ColorImage, [u8; 3])> {
    // The kind of picture is told from its contents: one the owner chose may
    // be a PNG whatever its name says.
    let image = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let image = if image.width().max(image.height()) > max_px {
        image.resize(max_px, max_px, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let average = vivid_colour(rgba.as_raw());
    Some((
        ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()),
        average,
    ))
}

/// The average colour of RGBA pixels, weighted by how opaque each one is, so
/// a logo's transparent surround does not drag it toward black.
pub fn average_colour(rgba: &[u8]) -> [u8; 3] {
    let mut sums = [0_u64; 3];
    let mut weight = 0_u64;
    // Every fourth pixel is plenty for an average and keeps this cheap.
    for pixel in rgba.chunks_exact(4).step_by(4) {
        let alpha = u64::from(pixel[3]);
        for (sum, channel) in sums.iter_mut().zip(pixel) {
            *sum += u64::from(*channel) * alpha;
        }
        weight += alpha;
    }
    if weight == 0 {
        return [0, 0, 0];
    }
    [
        (sums[0] / weight) as u8,
        (sums[1] / weight) as u8,
        (sums[2] / weight) as u8,
    ]
}

/// The colour a picture is known by: an average that leans hard toward its
/// colourful pixels, so a dark cover with one lit lamp gives the lamp's
/// colour and not the surrounding grey. Weighted by opacity as well.
pub fn vivid_colour(rgba: &[u8]) -> [u8; 3] {
    let mut sums = [0_u64; 3];
    let mut weight = 0_u64;
    for pixel in rgba.chunks_exact(4).step_by(4) {
        let (max, min) = (
            pixel[0].max(pixel[1]).max(pixel[2]),
            pixel[0].min(pixel[1]).min(pixel[2]),
        );
        // How far the pixel is from grey, squared: colour counts for far
        // more than its share of the picture.
        let colour = u64::from(max - min) + 8;
        let share = u64::from(pixel[3]) * colour * colour;
        for (sum, channel) in sums.iter_mut().zip(pixel) {
            *sum += u64::from(*channel) * share;
        }
        weight += share;
    }
    if weight == 0 {
        return [0, 0, 0];
    }
    [
        (sums[0] / weight) as u8,
        (sums[1] / weight) as u8,
        (sums[2] / weight) as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asks for `path` until it is there or has failed.
    fn wait_for(images: &mut Images, ctx: &Context, path: &Path, size: u32) -> Option<TextureHandle> {
        for _ in 0..2000 {
            let texture = images.get(ctx, path, size);
            if images.idle() {
                return images.get(ctx, path, size).or(texture);
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        None
    }

    #[test]
    fn a_png_is_shown_whatever_its_name_says() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("own.jpg");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([9, 200, 9, 255]))
            .save_with_format(&path, image::ImageFormat::Png)
            .unwrap();
        let ctx = Context::default();
        assert!(wait_for(&mut Images::default(), &ctx, &path, 64).is_some());
    }

    #[test]
    fn a_damaged_icon_in_the_cache_is_made_once_more() {
        let cache = tempfile::tempdir().unwrap();
        let kept = cache.path().join("icon-1.png");
        std::fs::write(&kept, b"cut sh").unwrap();
        let extract = |_: &Path, _: &Path| {
            if !kept.exists() {
                image::RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]))
                    .save(&kept)
                    .unwrap();
            }
            Some(kept.clone())
        };
        assert!(icon_image(Path::new("a.lnk"), cache.path(), ICON, extract).is_some());
        // The owner's own picture is left alone, however damaged.
        let elsewhere = tempfile::tempdir().unwrap();
        let own = elsewhere.path().join("mine.png");
        std::fs::write(&own, b"not a picture").unwrap();
        assert!(icon_image(Path::new("a.lnk"), cache.path(), ICON, |_, _| Some(own.clone())).is_none());
        assert!(own.exists());
    }

    #[test]
    fn a_larger_size_replaces_a_smaller_one_and_serves_both() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cover.png");
        image::RgbaImage::new(400, 200).save(&path).unwrap();
        let (ctx, mut images) = (Context::default(), Images::default());
        assert_eq!(wait_for(&mut images, &ctx, &path, 100).unwrap().resolution(), [100, 50]);
        // The small one stands in until the large one is ready.
        assert_eq!(images.get(&ctx, &path, 300).unwrap().resolution(), [100, 50]);
        assert_eq!(wait_for(&mut images, &ctx, &path, 300).unwrap().resolution(), [300, 150]);
        images.forget();
        assert_eq!(images.bytes(), 0);
    }

    #[test]
    fn what_is_held_stays_bounded_and_the_oldest_goes_first() {
        let (ctx, mut images) = (Context::default(), Images::default());
        let side = 1024;
        let each = side * side * 4;
        let count = KEEP / each + 10;
        for index in 0..count {
            let texture = ctx.load_texture(
                "t",
                ColorImage::filled([side, side], eframe::egui::Color32::RED),
                TextureOptions::LINEAR,
            );
            images.slots.insert(
                PathBuf::from(index.to_string()),
                vec![Slot {
                    size: 1024,
                    state: State::Ready(texture, [0; 3]),
                    used: index as u64,
                }],
            );
        }
        images.make_room(count as u64 + 5);
        assert!(images.bytes() <= KEEP && images.bytes() > KEEP / 2);
        assert!(!images.slots.contains_key(Path::new("0")));
        assert!(images.slots.contains_key(Path::new(&(count - 1).to_string())));
        // What was just drawn is never taken, however much there is.
        for slot in images.slots.values_mut().flatten() {
            slot.used = 500;
        }
        let held = images.bytes();
        images.make_room(500);
        assert_eq!(images.bytes(), held);
    }

    #[test]
    fn a_small_patch_of_colour_outweighs_a_field_of_grey() {
        // Nine parts dark grey, one part warm yellow.
        let mut picture = pixels([30, 30, 32, 255], 360);
        picture.extend(pixels([220, 190, 60, 255], 40));
        let [r, g, b] = vivid_colour(&picture);
        assert!(r > 150 && g > 130 && b < 90, "got {r} {g} {b}");
        // The plain average of the same picture is still nearly grey.
        let [r, _, b] = average_colour(&picture);
        assert!(r < 70 && r - b < 30);
        assert_eq!(vivid_colour(&[]), [0, 0, 0]);
    }

    fn pixels(colour: [u8; 4], count: usize) -> Vec<u8> {
        colour.iter().copied().cycle().take(count * 4).collect()
    }

    #[test]
    fn a_flat_picture_averages_to_its_colour() {
        assert_eq!(
            average_colour(&pixels([200, 40, 10, 255], 64)),
            [200, 40, 10]
        );
    }

    #[test]
    fn transparent_pixels_do_not_count() {
        let mut picture = pixels([0, 0, 0, 0], 64);
        picture.extend(pixels([90, 180, 30, 255], 64));
        assert_eq!(average_colour(&picture), [90, 180, 30]);
    }

    #[test]
    fn icons_are_kept_no_larger_than_the_display_shows() {
        assert_eq!(icon_size(1.0), 128);
        assert_eq!(icon_size(1.5), 128);
        assert_eq!(icon_size(2.0), 128);
        assert_eq!(icon_size(3.0), 256);
    }

    #[test]
    fn an_empty_or_fully_transparent_picture_is_black() {
        assert_eq!(average_colour(&[]), [0, 0, 0]);
        assert_eq!(average_colour(&pixels([255, 255, 255, 0], 16)), [0, 0, 0]);
    }
}
