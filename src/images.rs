//! Background image decoding and a texture cache.
//!
//! Nothing here runs before the first frame. The first request for a path
//! queues it for a worker thread and returns `None`; the texture appears on a
//! later frame once it has been decoded and scaled down.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};

const WORKERS: usize = 4;

/// What a worker should load.
enum Job {
    /// Decode a picture file, scaled to at most this many pixels on its longer side.
    File(PathBuf, u32),
    /// Get the Windows icon for a shortcut or program, caching it in this folder.
    Icon(PathBuf, PathBuf),
}

type Done = (PathBuf, Option<(ColorImage, [u8; 3])>);

enum Slot {
    Pending,
    /// The texture and the picture's average colour.
    Ready(TextureHandle, [u8; 3]),
    Failed,
}

/// Decodes images off the interface thread and keeps their textures.
pub struct Images {
    slots: HashMap<PathBuf, Slot>,
    jobs: Option<Sender<Job>>,
    done_tx: Sender<Done>,
    done_rx: Receiver<Done>,
}

impl Default for Images {
    fn default() -> Self {
        let (done_tx, done_rx) = channel();
        Self {
            slots: HashMap::new(),
            jobs: None,
            done_tx,
            done_rx,
        }
    }
}

impl Images {
    /// Returns the texture for `path`, scaled so its longer side is at most
    /// `max_px`. Returns `None` until the image has been decoded.
    pub fn get(&mut self, ctx: &Context, path: &Path, max_px: u32) -> Option<TextureHandle> {
        self.collect(ctx);
        match self.slots.get(path) {
            Some(Slot::Ready(texture, _)) => Some(texture.clone()),
            Some(Slot::Pending | Slot::Failed) => None,
            None => {
                self.slots.insert(path.to_owned(), Slot::Pending);
                let jobs = self
                    .jobs
                    .get_or_insert_with(|| spawn_workers(ctx, &self.done_tx));
                let _ = jobs.send(Job::File(path.to_owned(), max_px));
                None
            }
        }
    }

    /// Returns the icon for `source`, a shortcut or program. A `.png` source
    /// is used as the icon itself. Extracted icons are cached in `cache_dir`.
    pub fn icon(
        &mut self,
        ctx: &Context,
        source: &Path,
        cache_dir: &Path,
    ) -> Option<TextureHandle> {
        if source
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        {
            return self.get(ctx, source, 256);
        }
        self.collect(ctx);
        match self.slots.get(source) {
            Some(Slot::Ready(texture, _)) => Some(texture.clone()),
            Some(Slot::Pending | Slot::Failed) => None,
            None => {
                self.slots.insert(source.to_owned(), Slot::Pending);
                let jobs = self
                    .jobs
                    .get_or_insert_with(|| spawn_workers(ctx, &self.done_tx));
                let _ = jobs.send(Job::Icon(source.to_owned(), cache_dir.to_owned()));
                None
            }
        }
    }

    /// The average colour of the picture at `path`, once it has been decoded.
    pub fn average(&self, path: &Path) -> Option<[u8; 3]> {
        match self.slots.get(path) {
            Some(Slot::Ready(_, average)) => Some(*average),
            _ => None,
        }
    }

    /// Lets go of every decoded picture, which frees the graphics memory
    /// they hold. They are decoded again when next drawn. Pictures still
    /// being decoded are kept, so their results have somewhere to go.
    pub fn forget(&mut self) {
        self.slots.retain(|_, slot| matches!(slot, Slot::Pending));
    }

    /// True when no image is still being decoded.
    pub fn idle(&self) -> bool {
        !self
            .slots
            .values()
            .any(|slot| matches!(slot, Slot::Pending))
    }

    fn collect(&mut self, ctx: &Context) {
        while let Ok((path, image)) = self.done_rx.try_recv() {
            let slot = match image {
                Some((image, average)) => Slot::Ready(
                    ctx.load_texture(path.to_string_lossy(), image, TextureOptions::LINEAR),
                    average,
                ),
                None => Slot::Failed,
            };
            self.slots.insert(path, slot);
        }
    }
}

fn spawn_workers(ctx: &Context, done: &Sender<Done>) -> Sender<Job> {
    let (tx, rx) = channel::<Job>();
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..WORKERS {
        let rx = Arc::clone(&rx);
        let done = done.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            loop {
                let job = rx.lock().ok().and_then(|rx| rx.recv().ok());
                let Some(job) = job else { break };
                let (path, image) = match job {
                    Job::File(path, max_px) => {
                        let image = decode(&path, max_px);
                        (path, image)
                    }
                    Job::Icon(source, cache_dir) => {
                        let image = crate::apps::icon_png(&source, &cache_dir)
                            .and_then(|png| decode(&png, 256));
                        (source, image)
                    }
                };
                if done.send((path, image)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
    }
    tx
}

fn decode(path: &Path, max_px: u32) -> Option<(ColorImage, [u8; 3])> {
    let image = image::open(path).ok()?;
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
    use super::{average_colour, vivid_colour};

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
    fn an_empty_or_fully_transparent_picture_is_black() {
        assert_eq!(average_colour(&[]), [0, 0, 0]);
        assert_eq!(average_colour(&pixels([255, 255, 255, 0], 16)), [0, 0, 0]);
    }
}
