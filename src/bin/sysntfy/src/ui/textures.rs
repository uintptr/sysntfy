//! Pictures of messages and topics, ready to be drawn.

use std::collections::HashMap;

use anyhow::Result;
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use image::RgbaImage;

use crate::backend::{ImageLoader, Session};

/// Keeps the pictures on screen as textures, and loads missing ones in the background.
pub struct Textures {
    loader: ImageLoader<ColorImage>,
    /// Textures by URL, or `None` while a picture is loading or if it is unusable.
    loaded: HashMap<String, Option<TextureHandle>>,
}

fn to_color_image(picture: &RgbaImage) -> ColorImage {
    let size = [picture.width() as usize, picture.height() as usize];
    ColorImage::from_rgba_unmultiplied(size, picture)
}

impl Textures {
    /// Start loading pictures for a session.
    ///
    /// # Errors
    ///
    /// Returns an error if the background thread cannot be started.
    pub fn new(session: &Session) -> Result<Self> {
        Ok(Self {
            loader: session.image_loader(to_color_image)?,
            loaded: HashMap::new(),
        })
    }

    /// Turn finished pictures into textures. Call once per frame.
    pub fn poll(&mut self, ctx: &Context) {
        for (url, picture) in self.loader.finished() {
            let texture =
                picture.map(|picture| ctx.load_texture(&url, picture, TextureOptions::LINEAR));
            self.loaded.insert(url, texture);
        }
    }

    /// Get a picture, requesting it first if needed.
    ///
    /// # Returns
    ///
    /// The texture, or `None` while it is loading or if it is unusable.
    pub fn get<S>(&mut self, url: S) -> Option<&TextureHandle>
    where
        S: AsRef<str>,
    {
        let url = url.as_ref();
        if !self.loaded.contains_key(url) {
            self.loader.request(url);
            self.loaded.insert(url.to_owned(), None);
        }
        self.loaded.get(url)?.as_ref()
    }

    /// Free all textures. They are loaded again from the cache when needed.
    pub fn clear(&mut self) {
        self.loaded.clear();
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::Color32;

    use super::*;

    #[test]
    fn pixels_keep_their_place_and_color() {
        let mut picture = RgbaImage::new(3, 2);
        picture.put_pixel(2, 1, [255, 0, 0, 255].into());

        let converted = to_color_image(&picture);

        assert_eq!(converted.resolution(), [3, 2]);
        assert_eq!(converted.pixels().last(), Some(&Color32::RED));
        assert_eq!(converted.pixels().first(), Some(&Color32::TRANSPARENT));
    }
}
