//! Pictures of topics: files such as `cron.png` in one folder. Messages without an icon get the one of
//! their topic. ntfy does not have this.

use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Cursor},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::UNIX_EPOCH,
};

use image::{ImageFormat, ImageReader, Limits};
use serde::Serialize;

use crate::{
    error::{self, Refusal, RequestError},
    event::is_name,
};

/// Largest picture, in bytes. Notifications on the iPhone leave out larger ones, and also those with
/// longer sides, see `ImageLoader.swift`.
pub const SIZE_LIMIT: usize = 1024 * 1024;
const SIDE_LIMIT: u32 = 1024;
/// How much memory a picture can take, which a small file could otherwise make huge.
const MEMORY_LIMIT: u64 = 32 * 1024 * 1024;
/// The formats that all apps can show, and how their files end. The first file of a topic counts.
const FORMATS: [(ImageFormat, &str); 2] = [(ImageFormat::Png, "png"), (ImageFormat::Jpeg, "jpg")];
/// A picture that is not complete yet. No topic can have this name.
const UNFINISHED: &str = ".new";

/// The picture of a topic.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Icon {
    /// Name of the topic.
    pub topic: String,
    /// Address of the picture.
    pub url: String,
}

/// The folder with the pictures.
///
/// It is read each time, so that it does not matter how a file gets there.
#[derive(Debug)]
pub struct Icons {
    folder: PathBuf,
    base_url: String,
    /// Only one request at a time can change files.
    changes: Mutex<()>,
}

/// Find out which topic a file is for, and its format.
fn parse_name(name: &str) -> Option<(&str, ImageFormat)> {
    let (topic, ending) = name.rsplit_once('.')?;
    let (format, _) = FORMATS.into_iter().find(|(_, known)| *known == ending)?;
    is_name(topic).then_some((topic, format))
}

/// Whether a JPEG file has its end. The decoder would only make up what is missing.
fn has_end(jpeg: &[u8]) -> bool {
    let mut rest = jpeg;
    // Each part starts with FF and its kind. In the pixels, only 00 or D0 to D7 can follow FF.
    while let Some(start) = rest
        .windows(2)
        .position(|pair| matches!(pair, [0xff, kind] if !matches!(kind, 0x00 | 0xd0..=0xd7 | 0xff)))
    {
        let length = match rest.get(start..) {
            // What comes after the end does not matter. Some phones put a video there.
            Some([_, 0xd9, ..]) => return true,
            // The start of the file is the only part without a length.
            Some([_, 0xd8, ..]) => 0,
            // The content of a part can be a whole small picture, which has an end too.
            Some([_, _, high, low, ..]) => u16::from_be_bytes([*high, *low]),
            _ => return false,
        };
        let next = start.saturating_add(2).saturating_add(length.into());
        rest = rest.get(next..).unwrap_or_default();
    }
    false
}

/// Check a picture, and find out how its file has to end.
fn check(picture: &[u8]) -> Result<&'static str, Refusal> {
    if picture.len() > SIZE_LIMIT {
        return Err(error::ICON_TOO_LARGE);
    }
    let format = image::guess_format(picture).map_err(|_| error::ICON_INVALID)?;
    let (_, ending) = FORMATS
        .into_iter()
        .find(|(known, _)| *known == format)
        .ok_or(error::ICON_INVALID)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(SIDE_LIMIT);
    limits.max_image_height = Some(SIDE_LIMIT);
    limits.max_alloc = Some(MEMORY_LIMIT);
    let mut reader = ImageReader::with_format(Cursor::new(picture), format);
    reader.limits(limits);
    reader.decode().map_err(|_| error::ICON_INVALID)?;
    if format == ImageFormat::Jpeg && !has_end(picture) {
        return Err(error::ICON_INVALID);
    }
    Ok(ending)
}

/// Find out whether files in a folder can be changed. This leaves nothing there.
fn try_out(folder: &Path) -> io::Result<()> {
    let file = folder.join(UNFINISHED);
    fs::write(&file, [])?;
    fs::remove_file(file)
}

/// Make sure that files in a folder can be changed, as far as that is possible without root.
fn repair(folder: &Path) -> io::Result<()> {
    let Err(error) = try_out(folder) else {
        return Ok(());
    };
    // This only works if the folder belongs to this user.
    let mut permissions = fs::metadata(folder)?.permissions();
    permissions.set_mode(permissions.mode() | 0o700);
    if fs::set_permissions(folder, permissions)
        .and_then(|()| try_out(folder))
        .is_ok()
    {
        return Ok(());
    }
    // One that belongs to someone else, such as root, can be replaced if it is empty. Otherwise,
    // `remove_dir` does nothing except to fail.
    fs::remove_dir(folder)
        .and_then(|()| fs::create_dir(folder))
        .map_err(|_| error)
}

impl Icons {
    /// Use a folder, which is created if it is not there.
    ///
    /// If its files cannot be changed, this says so in the log. The pictures in it still work.
    ///
    /// # Arguments
    ///
    /// * `folder` - The folder
    /// * `base_url` - Address of this server
    ///
    /// # Errors
    ///
    /// Returns an error if the folder cannot be created.
    pub fn open<P, S>(folder: P, base_url: S) -> io::Result<Self>
    where
        P: AsRef<Path>,
        S: AsRef<str>,
    {
        let folder = folder.as_ref();
        fs::create_dir_all(folder)?;
        if let Err(error) = repair(folder) {
            tracing::warn!(
                %error,
                "cannot change the pictures in {}, which has to belong to the user of this server \
                 (65534 in the container)",
                folder.display()
            );
        }
        Ok(Self {
            folder: folder.to_owned(),
            base_url: base_url.as_ref().to_owned(),
            changes: Mutex::new(()),
        })
    }

    fn file(&self, topic: &str, ending: &str) -> PathBuf {
        self.folder.join(format!("{topic}.{ending}"))
    }

    /// The address of the picture of a topic, if it has one.
    ///
    /// # Arguments
    ///
    /// * `topic` - Name of the topic
    pub fn url<S>(&self, topic: S) -> Option<String>
    where
        S: AsRef<str>,
    {
        let topic = topic.as_ref();
        FORMATS.into_iter().find_map(|(_, ending)| {
            // Not `fs::metadata`, which also works for a file that cannot be read.
            let file = File::open(self.file(topic, ending)).ok()?.metadata().ok()?;
            let changed = file.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            // The apps keep pictures, so one that changes needs another address.
            let version = changed.as_millis();
            file.is_file()
                .then(|| format!("{}/icons/{topic}.{ending}?v={version}", self.base_url))
        })
    }

    /// Get a picture.
    ///
    /// If the topic now has one in another format, this is that one: messages keep the address that
    /// they have.
    ///
    /// # Arguments
    ///
    /// * `name` - Name of its file, from an address
    ///
    /// # Returns
    ///
    /// Its media type and content
    ///
    /// # Errors
    ///
    /// Returns an error if there is no such picture, or if it cannot be read.
    pub fn read<S>(&self, name: S) -> Result<(&'static str, Vec<u8>), RequestError>
    where
        S: AsRef<str>,
    {
        let name = name.as_ref();
        let (topic, wanted) = parse_name(name).ok_or(error::NOT_FOUND)?;
        let mut formats = FORMATS;
        // `false` comes first.
        formats.sort_by_key(|(format, _)| *format != wanted);
        for (format, ending) in formats {
            match fs::read(self.file(topic, ending)) {
                Ok(picture) => return Ok((format.to_mime_type(), picture)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(RequestError::Icons(error)),
            }
        }
        Err(error::NOT_FOUND.into())
    }

    /// Get the topics that have a picture, in alphabetical order.
    ///
    /// # Errors
    ///
    /// Returns an error if the folder cannot be read.
    pub fn list(&self) -> Result<Vec<Icon>, RequestError> {
        let names = fs::read_dir(&self.folder)
            .and_then(|files| {
                files
                    .map(|file| file.map(|file| file.file_name()))
                    .collect::<io::Result<Vec<_>>>()
            })
            .map_err(RequestError::Icons)?;
        // A topic can have a file in each format.
        let topics: BTreeSet<&str> = names
            .iter()
            .filter_map(|name| parse_name(name.to_str()?).map(|(topic, _)| topic))
            .collect();
        Ok(topics
            .into_iter()
            .filter_map(|topic| {
                Some(Icon {
                    url: self.url(topic)?,
                    topic: topic.to_owned(),
                })
            })
            .collect())
    }

    /// Delete the files of a topic, except for one. Returns whether there were any.
    fn remove(&self, topic: &str, except: Option<&str>) -> io::Result<bool> {
        let mut is_removed = false;
        for (_, ending) in FORMATS {
            if except == Some(ending) {
                continue;
            }
            match fs::remove_file(self.file(topic, ending)) {
                Ok(()) => is_removed = true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(is_removed)
    }

    /// Give a topic a picture, or replace it.
    ///
    /// # Arguments
    ///
    /// * `topic` - Name of the topic
    /// * `picture` - Content of a PNG or JPEG file
    ///
    /// # Errors
    ///
    /// Returns an error if it is not such a picture, if it is too large, or if it cannot be written.
    pub fn set<S>(&self, topic: S, picture: &[u8]) -> Result<Icon, RequestError>
    where
        S: AsRef<str>,
    {
        let topic = topic.as_ref();
        let ending = check(picture)?;
        let unfinished = self.folder.join(UNFINISHED);
        let _changes = self.changes.lock().unwrap_or_else(PoisonError::into_inner);
        // Under another name first, so that nobody gets half of it.
        fs::write(&unfinished, picture)
            .and_then(|()| fs::rename(&unfinished, self.file(topic, ending)))
            .and_then(|()| self.remove(topic, Some(ending)))
            .map_err(RequestError::Icons)?;
        Ok(Icon {
            url: self
                .url(topic)
                .ok_or_else(|| RequestError::Icons(io::ErrorKind::NotFound.into()))?,
            topic: topic.to_owned(),
        })
    }

    /// Delete the picture of a topic. Messages that are there already keep its address.
    ///
    /// # Arguments
    ///
    /// * `topic` - Name of the topic
    ///
    /// # Errors
    ///
    /// Returns an error if it has none, or if it cannot be deleted.
    pub fn delete<S>(&self, topic: S) -> Result<(), RequestError>
    where
        S: AsRef<str>,
    {
        let _changes = self.changes.lock().unwrap_or_else(PoisonError::into_inner);
        if self
            .remove(topic.as_ref(), None)
            .map_err(RequestError::Icons)?
        {
            Ok(())
        } else {
            Err(error::ICON_NOT_FOUND.into())
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use image::RgbImage;
    use std::{env, process};

    /// A picture with one color.
    pub fn picture(format: ImageFormat, width: u32, height: u32) -> Vec<u8> {
        let mut file = Cursor::new(Vec::new());
        RgbImage::new(width, height)
            .write_to(&mut file, format)
            .unwrap();
        file.into_inner()
    }

    /// An empty folder for one test, which is deleted in the end.
    pub struct Folder(pub PathBuf);

    impl Folder {
        pub fn new(name: &str) -> Self {
            let name = format!("ntfy-server-{}-{name}", process::id());
            Self(env::temp_dir().join(name))
        }

        pub fn icons(&self) -> Icons {
            Icons::open(&self.0, "https://ntfy.example.com").unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn refusal<T>(result: Result<T, RequestError>) -> Refusal {
        match result {
            Err(RequestError::Refused(refusal)) => refusal,
            Err(error) => panic!("{error}"),
            Ok(_) => panic!("not refused"),
        }
    }

    /// The topics and files in the list, without the versions.
    fn listed(icons: &Icons) -> Vec<(String, String)> {
        let icons = icons.list().unwrap().into_iter();
        icons
            .map(|icon| {
                let (url, version) = icon.url.split_once("?v=").unwrap();
                assert!(version.parse::<u64>().unwrap() > 0);
                (icon.topic, url.to_owned())
            })
            .collect()
    }

    fn entry(topic: &str, file: &str) -> (String, String) {
        let url = format!("https://ntfy.example.com/icons/{file}");
        (topic.to_owned(), url)
    }

    #[test]
    fn pictures_can_be_set_replaced_and_deleted() {
        let folder = Folder::new("set");
        let icons = folder.icons();
        let png = picture(ImageFormat::Png, 1024, 1024);
        let jpeg = picture(ImageFormat::Jpeg, 20, 10);
        assert_eq!(listed(&icons), []);

        let icon = icons.set("cron", &png).unwrap();
        icons.set("builds", &jpeg).unwrap();

        assert_eq!(icons.url("cron"), Some(icon.url));
        assert_eq!(
            listed(&icons),
            [entry("builds", "builds.jpg"), entry("cron", "cron.png")]
        );
        assert_eq!(icons.read("cron.png").unwrap(), ("image/png", png));

        icons.set("cron", &jpeg).unwrap();

        assert!(!folder.0.join("cron.png").exists());
        // Messages from before still have the old address.
        for name in ["cron.jpg", "cron.png"] {
            assert_eq!(icons.read(name).unwrap(), ("image/jpeg", jpeg.clone()));
        }

        icons.delete("cron").unwrap();

        assert_eq!(refusal(icons.read("cron.png")), error::NOT_FOUND);
        assert_eq!(refusal(icons.delete("cron")), error::ICON_NOT_FOUND);
        assert_eq!(icons.url("cron"), None);
        assert_eq!(listed(&icons), [entry("builds", "builds.jpg")]);
    }

    #[test]
    fn files_can_get_there_in_other_ways() {
        let folder = Folder::new("files");
        let icons = folder.icons();
        for name in [
            "a.png", "a.jpg", "b.jpg", "c.gif", "d e.png", ".png", UNFINISHED,
        ] {
            fs::write(folder.0.join(name), name).unwrap();
        }
        fs::create_dir(folder.0.join("folder.png")).unwrap();

        assert_eq!(listed(&icons), [entry("a", "a.png"), entry("b", "b.jpg")]);
        for name in [
            "c.gif", "d e.png", ".png", UNFINISHED, "../a.png", "a", "x.png",
        ] {
            assert_eq!(refusal(icons.read(name)), error::NOT_FOUND, "{name}");
        }
    }

    fn forbid(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn a_folder_that_is_not_writable_is_repaired() {
        let folder = Folder::new("repair");
        fs::create_dir(&folder.0).unwrap();
        fs::write(folder.0.join("a.png"), "picture").unwrap();
        forbid(&folder.0, 0o555);

        let icons = folder.icons();

        icons.set("b", &picture(ImageFormat::Png, 1, 1)).unwrap();
        assert_eq!(listed(&icons), [entry("a", "a.png"), entry("b", "b.png")]);
    }

    #[test]
    fn a_picture_that_cannot_be_read_is_not_there() {
        let folder = Folder::new("unreadable");
        let icons = folder.icons();
        let file = folder.0.join("cron.png");
        fs::write(&file, "picture").unwrap();
        forbid(&file, 0o000);

        // Root can read everything.
        assert_eq!(icons.url("cron").is_some(), File::open(file).is_ok());
    }

    #[test]
    fn a_folder_with_pictures_is_used_as_it_is() {
        let folder = Folder::new("full");
        // Files cannot be changed, because a folder is in the way. This also works as root, who can
        // write to every folder.
        fs::create_dir_all(folder.0.join(UNFINISHED)).unwrap();
        fs::write(folder.0.join("cron.png"), "picture").unwrap();

        let icons = folder.icons();

        assert_eq!(icons.read("cron.png").unwrap().1, b"picture");
        let result = icons.set("cron", &picture(ImageFormat::Png, 1, 1));
        assert!(matches!(result, Err(RequestError::Icons(_))));
    }

    #[test]
    fn a_changed_picture_has_another_address() {
        let folder = Folder::new("changed");
        let icons = folder.icons();
        let file = folder.0.join("cron.png");
        let old = icons.set("cron", &picture(ImageFormat::Png, 1, 1)).unwrap();

        let later =
            fs::metadata(&file).unwrap().modified().unwrap() + std::time::Duration::from_secs(1);
        fs::File::options()
            .write(true)
            .open(&file)
            .and_then(|file| file.set_modified(later))
            .unwrap();

        assert_ne!(icons.url("cron"), Some(old.url));
    }

    #[test]
    fn other_files_are_refused() {
        let folder = Folder::new("refused");
        let icons = folder.icons();
        let png = picture(ImageFormat::Png, 300, 300);
        let half = png.get(..png.len() / 2).unwrap();
        let jpeg = picture(ImageFormat::Jpeg, 300, 300);
        let half_jpeg = jpeg.get(..jpeg.len() / 2).unwrap();
        for (file, expected) in [
            (b"".as_slice(), error::ICON_INVALID),
            (b"text", error::ICON_INVALID),
            (half, error::ICON_INVALID),
            (half_jpeg, error::ICON_INVALID),
            (&picture(ImageFormat::Gif, 10, 10), error::ICON_INVALID),
            (&picture(ImageFormat::Png, 1025, 1), error::ICON_INVALID),
            (&picture(ImageFormat::Jpeg, 1, 1025), error::ICON_INVALID),
            (&vec![0; SIZE_LIMIT + 1], error::ICON_TOO_LARGE),
        ] {
            assert_eq!(refusal(icons.set("cron", file)), expected);
        }
        assert_eq!(listed(&icons), []);
    }

    #[test]
    fn only_the_end_of_the_picture_itself_counts() {
        let jpeg = picture(ImageFormat::Jpeg, 300, 300);
        let (start, others) = jpeg.split_at(2);
        let small = picture(ImageFormat::Jpeg, 8, 8);
        let length = u16::try_from(small.len() + 2).unwrap().to_be_bytes();
        let with_small = [start, &[0xff, 0xe1], &length, &small, others].concat();

        assert!(has_end(&with_small));
        assert!(!has_end(with_small.get(..with_small.len() - 100).unwrap()));
        // Something else that looks like the start of pixels.
        assert!(has_end(&[jpeg.as_slice(), &[0, 0xff, 0xda, 0]].concat()));
    }

    #[test]
    fn a_folder_that_is_gone_is_not_the_fault_of_the_client() {
        let folder = Folder::new("gone");
        let icons = folder.icons();
        fs::remove_dir(&folder.0).unwrap();

        let results = [
            icons.list().map(drop),
            icons
                .set("cron", &picture(ImageFormat::Png, 1, 1))
                .map(drop),
        ];

        for result in results {
            assert!(matches!(result, Err(RequestError::Icons(_))));
        }
        fs::create_dir(&folder.0).unwrap();
    }
}
