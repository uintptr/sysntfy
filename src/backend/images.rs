//! Downloads, caches, and decodes message icons and pictures.

use std::{
    io::{self, Cursor},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

use image::{ImageReader, Limits, RgbaImage};
use thiserror::Error;
use ureq::Agent;

use super::{
    clock,
    store::{Store, StoreError},
};

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_DOWNLOAD_BYTES: u64 = 8 * 1024 * 1024;
/// Limits that stop a small file from decoding into a huge picture.
const MAX_DECODED_SIDE: u32 = 10_000;
const MAX_DECODED_BYTES: u64 = 256 * 1024 * 1024;
/// Pictures are scaled down to this size before they are shown.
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

/// Loads images in the background. `P` is the type of picture that the user interface draws.
pub struct ImageLoader<P> {
    requests: Sender<String>,
    results: Receiver<(String, Option<P>)>,
}

fn decode(data: &[u8]) -> Result<RgbaImage, ImageError> {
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
    Ok(picture.into_rgba8())
}

fn load(agent: &Agent, store: &Store, url: &str) -> Result<RgbaImage, ImageError> {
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

impl<P> ImageLoader<P>
where
    P: Send + 'static,
{
    /// Start the background thread.
    ///
    /// # Arguments
    ///
    /// * `store` - Database connection used only by this thread
    /// * `convert` - Turns decoded pixels into a picture, on this thread
    /// * `wake` - Called whenever an image is finished
    ///
    /// # Errors
    ///
    /// Returns an error if the thread cannot be started.
    pub fn spawn<C, F>(store: Store, convert: C, wake: F) -> io::Result<Self>
    where
        C: Fn(&RgbaImage) -> P + Send + 'static,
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
                // The loop ends when the `ImageLoader`, and with it the `Sender`, is dropped.
                for url in request_receiver {
                    let picture = load(&agent, &store, &url)
                        .map(|picture| convert(&picture))
                        .inspect_err(|error| tracing::warn!("image not shown: {error}"))
                        .ok();
                    if result_sender.send((url, picture)).is_err() {
                        return;
                    }
                    wake();
                }
            })?;
        Ok(Self { requests, results })
    }

    /// Ask for an image. It arrives through [`ImageLoader::finished`], after a wake-up.
    pub fn request<S>(&self, url: S)
    where
        S: Into<String>,
    {
        if self.requests.send(url.into()).is_err() {
            tracing::error!("the image thread has stopped");
        }
    }

    /// Images that arrived since the last call: their URLs, and `None` for unusable ones.
    pub fn finished(&self) -> impl Iterator<Item = (String, Option<P>)> {
        self.results.try_iter()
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
    fn cached_image_is_converted_and_a_bad_one_reported() {
        let store = Store::open(":memory:").unwrap();
        store.save_image("https://a", &png(20, 10), 1).unwrap();
        store.save_image("https://b", b"junk", 1).unwrap();
        let (done, finished) = mpsc::channel();
        let wake = move || done.send(()).unwrap();
        let loader = ImageLoader::spawn(store, RgbaImage::width, wake).unwrap();

        for url in ["https://a", "https://b"] {
            loader.request(url);
            finished.recv().unwrap();
        }

        let images: Vec<_> = loader.finished().collect();
        let expected = [
            ("https://a".to_owned(), Some(20)),
            ("https://b".to_owned(), None),
        ];
        assert_eq!(images, expected);
    }

    #[test]
    fn small_images_keep_their_size_and_large_ones_shrink() {
        assert_eq!(decode(&png(20, 10)).unwrap().dimensions(), (20, 10));
        assert_eq!(decode(&png(1600, 400)).unwrap().dimensions(), (800, 200));
    }

    #[test]
    fn rejects_oversized_and_invalid_images() {
        assert!(decode(&png(MAX_DECODED_SIDE + 1, 1)).is_err());
        assert!(decode(b"<html>not an image</html>").is_err());
    }
}
