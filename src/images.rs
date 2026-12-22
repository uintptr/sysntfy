//! Downloads, caches, and decodes message icons and image attachments.

use std::{
    collections::HashMap,
    io::{self, Cursor},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use image::{ImageReader, Limits};
use thiserror::Error;
use ureq::Agent;

use crate::{
    clock,
    store::{Store, StoreError},
};

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_DOWNLOAD_BYTES: u64 = 8 * 1024 * 1024;
/// Limits that stop a small file from decoding into a huge picture.
const MAX_DECODED_SIDE: u32 = 10_000;
const MAX_DECODED_BYTES: u64 = 256 * 1024 * 1024;
/// Pictures are scaled down to this size before they are sent to the GPU.
const THUMBNAIL_SIDE: u32 = 800;

#[derive(Debug, Error)]
enum ImageError {
    #[error("download failed: {0}")]
    Download(#[from] ureq::Error),
    #[error("cannot decode the image: {0}")]
    Decode(#[from] image::ImageError),
    #[error("cannot read the image: {0}")]
    Io(#[from] io::Error),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Progress of one image.
enum Slot {
    Loading,
    Ready(TextureHandle),
    Failed,
}

/// Loads images in the background and keeps the visible ones as textures.
pub struct ImageLoader {
    requests: Sender<String>,
    results: Receiver<(String, Option<ColorImage>)>,
    slots: HashMap<String, Slot>,
}

fn decode(data: &[u8]) -> Result<ColorImage, ImageError> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODED_SIDE);
    limits.max_image_height = Some(MAX_DECODED_SIDE);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format()?;
    reader.limits(limits);
    let mut picture = reader.decode()?;
    if picture.width().max(picture.height()) > THUMBNAIL_SIDE {
        picture = picture.thumbnail(THUMBNAIL_SIDE, THUMBNAIL_SIDE);
    }
    let pixels = picture.into_rgba8();
    let size = [pixels.width() as usize, pixels.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, &pixels))
}

fn load(agent: &Agent, store: &Store, url: &str) -> Result<ColorImage, ImageError> {
    if let Some(data) = store.image(url)? {
        return decode(&data);
    }
    let data = agent
        .get(url)
        .call()?
        .body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD_BYTES)
        .read_to_vec()?;
    // Decode first, so only usable images are cached.
    let picture = decode(&data)?;
    store.save_image(url, &data, clock::now())?;
    Ok(picture)
}

impl ImageLoader {
    /// Start the background thread.
    ///
    /// # Arguments
    ///
    /// * `store` - Database connection used only by this thread
    /// * `wake` - Called whenever an image is finished
    ///
    /// # Errors
    ///
    /// Returns an error if the thread cannot be started.
    pub fn spawn<F>(store: Store, wake: F) -> io::Result<Self>
    where
        F: Fn() + Send + 'static,
    {
        let (requests, request_receiver) = mpsc::channel::<String>();
        let (result_sender, results) = mpsc::channel();
        let agent: Agent = Agent::config_builder()
            .timeout_global(Some(DOWNLOAD_TIMEOUT))
            .build()
            .into();
        thread::Builder::new()
            .name("image-loader".to_owned())
            .spawn(move || {
                // The loop ends when the UI drops its `Sender`.
                for url in request_receiver {
                    let picture = load(&agent, &store, &url)
                        .inspect_err(|error| tracing::warn!("image not shown: {error}"))
                        .ok();
                    if result_sender.send((url, picture)).is_err() {
                        return;
                    }
                    wake();
                }
            })?;
        Ok(Self {
            requests,
            results,
            slots: HashMap::new(),
        })
    }

    /// Turn finished downloads into textures. Call once per frame.
    pub fn poll(&mut self, ctx: &Context) {
        for (url, picture) in self.results.try_iter() {
            let slot = picture.map_or(Slot::Failed, |picture| {
                Slot::Ready(ctx.load_texture(&url, picture, TextureOptions::LINEAR))
            });
            self.slots.insert(url, slot);
        }
    }

    /// Get an image, requesting it first if needed.
    ///
    /// # Returns
    ///
    /// The texture, or `None` while it is loading or if it is unusable.
    pub fn get<S>(&mut self, url: S) -> Option<&TextureHandle>
    where
        S: AsRef<str>,
    {
        let url = url.as_ref();
        if !self.slots.contains_key(url) {
            let slot = match self.requests.send(url.to_owned()) {
                Ok(()) => Slot::Loading,
                Err(_) => Slot::Failed,
            };
            self.slots.insert(url.to_owned(), slot);
        }
        match self.slots.get(url) {
            Some(Slot::Ready(texture)) => Some(texture),
            Some(Slot::Loading | Slot::Failed) | None => None,
        }
    }

    /// Free all textures. They are loaded again from the cache when needed.
    pub fn clear(&mut self) {
        self.slots.clear();
    }
}

#[cfg(test)]
mod tests {
    use image::{DynamicImage, ImageFormat};

    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut data = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(width, height)
            .write_to(&mut data, ImageFormat::Png)
            .unwrap();
        data.into_inner()
    }

    #[test]
    fn small_images_keep_their_size_and_large_ones_shrink() {
        assert_eq!(decode(&png(20, 10)).unwrap().resolution(), [20, 10]);
        assert_eq!(decode(&png(1600, 400)).unwrap().resolution(), [800, 200]);
    }

    #[test]
    fn rejects_oversized_and_invalid_images() {
        assert!(decode(&png(MAX_DECODED_SIDE + 1, 1)).is_err());
        assert!(decode(b"<html>not an image</html>").is_err());
    }
}
