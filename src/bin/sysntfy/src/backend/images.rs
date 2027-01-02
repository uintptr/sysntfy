//! Downloads, caches, and decodes the icons and pictures of messages and topics.

use std::{
    io::{self, Cursor},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage, imageops::FilterType,
    metadata::Orientation,
};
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
/// Longest side of a new picture of a topic. With one byte for each color, it is smaller than the 1 MB
/// that the server accepts, even if it cannot be compressed.
const TOPIC_PICTURE_SIDE: u32 = 480;

/// Why an image cannot be used.
#[derive(Debug, Error)]
pub enum ImageError {
    /// It did not arrive.
    #[error("download failed: {0}")]
    Download(#[from] ureq::Error),
    /// It is not an image, or one that is too large or of an unknown kind.
    #[error("cannot decode the image: {0}")]
    Decode(#[from] image::ImageError),
    /// Its kind could not be found out.
    #[error("cannot read the image: {0}")]
    Io(#[from] io::Error),
    /// The cache does not work.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Loads images in the background. `P` is the type of picture that the user interface draws.
pub struct ImageLoader<P> {
    requests: Sender<String>,
    results: Receiver<(String, Option<P>)>,
}

/// Read an image file, unless the picture would be huge.
fn read(data: &[u8]) -> Result<DynamicImage, ImageError> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODED_SIDE);
    limits.max_image_height = Some(MAX_DECODED_SIDE);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format()?;
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder()?;
    limits.reserve(decoder.total_bytes())?;
    // The decoder can only use what the picture leaves.
    decoder.set_limits(limits)?;
    // Photos can be stored sideways, with a note that says which way is up.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

fn decode(data: &[u8]) -> Result<RgbaImage, ImageError> {
    let mut picture = read(data)?;
    if picture.width().max(picture.height()) > THUMBNAIL_SIDE {
        picture = picture.thumbnail(THUMBNAIL_SIDE, THUMBNAIL_SIDE);
    }
    Ok(picture.into_rgba8())
}

/// Turn any picture, such as a photo, into one that the server accepts: a square PNG file.
///
/// It gets the middle of the picture, and is never enlarged.
///
/// # Arguments
///
/// * `data` - Content of the image file
///
/// # Errors
///
/// Returns `ImageError` if the file is not a picture, or if it is too large.
pub fn topic_picture(data: &[u8]) -> Result<Vec<u8>, ImageError> {
    let picture = read(data)?;
    let side = TOPIC_PICTURE_SIDE
        .min(picture.width())
        .min(picture.height());
    let mut file = Cursor::new(Vec::new());
    picture
        .resize_to_fill(side, side, FilterType::Triangle)
        .into_rgba8()
        .write_to(&mut file, ImageFormat::Png)?;
    Ok(file.into_inner())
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
pub mod tests {
    use image::{ImageEncoder, Luma, codecs::png::PngEncoder};

    use super::*;

    /// A black picture as a PNG file.
    pub fn png(width: u32, height: u32) -> Vec<u8> {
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
    fn picture_of_a_topic_is_a_square_that_is_never_enlarged() {
        for (width, height, side) in [
            (1000, 500, 480),
            (500, 2000, 480),
            (30, 20, 20),
            (480, 480, 480),
            (900, 1, 1),
        ] {
            let picture = decode(&topic_picture(&png(width, height)).unwrap()).unwrap();

            assert_eq!(picture.dimensions(), (side, side), "{width}x{height}");
        }
        assert!(topic_picture(b"text").is_err());
    }

    #[test]
    fn photos_are_turned_the_right_way() {
        // Only the left half is white. The note says that this is the top of the photo.
        let stored = image::GrayImage::from_fn(40, 40, |x, _| Luma([if x < 20 { 255 } else { 0 }]));
        let note = [
            b"II*\0\x08\0\0\0\x01\0".as_slice(),
            b"\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0",
        ];
        let mut file = Vec::new();
        let mut encoder = PngEncoder::new(&mut file);
        encoder.set_exif_metadata(note.concat()).unwrap();
        encoder
            .write_image(&stored, 40, 40, image::ExtendedColorType::L8)
            .unwrap();

        let picture = decode(&topic_picture(&file).unwrap()).unwrap();

        assert_eq!(picture.get_pixel(35, 5).0, [255; 4]);
        assert_eq!(picture.get_pixel(5, 35).0, [0, 0, 0, 255]);
    }

    #[test]
    fn decoder_shares_the_memory_limit_with_the_picture() {
        // The only frame of this GIF is narrower than the picture, so it needs memory of its own.
        let (width, height) = (8000_u16.to_le_bytes(), 8000_u16.to_le_bytes());
        let file = [
            b"GIF89a".as_slice(),
            &width,
            &height,
            b"\x80\0\0\0\0\0\xff\xff\xff",
            b",\0\0\0\0",
            &7999_u16.to_le_bytes(),
            &height,
            b"\0\x02\x01\x2c\0;",
        ];

        assert!(matches!(
            decode(&file.concat()),
            Err(ImageError::Decode(image::ImageError::Limits(_)))
        ));
    }

    #[test]
    fn rejects_oversized_and_invalid_images() {
        assert!(decode(&png(MAX_DECODED_SIDE + 1, 1)).is_err());
        assert!(decode(b"<html>not an image</html>").is_err());
    }
}
