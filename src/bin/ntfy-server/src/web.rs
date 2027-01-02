//! What all pages for browsers have in common: their frame, style and fonts.

use build_info::VERSION;
use maud::{DOCTYPE, Html, html};

// The compiler puts the content of these files into the program.
/// What the pages need, so that they also work without the internet: name, media type and content.
const FILES: [(&str, &str, &[u8]); 9] = [
    (
        "pico.css",
        "text/css; charset=utf-8",
        include_bytes!("../web/pico.classless.min.css"),
    ),
    (
        "style.css",
        "text/css; charset=utf-8",
        include_bytes!("../web/style.css"),
    ),
    (
        "script.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../web/script.js"),
    ),
    (
        "chart.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../web/chart.js"),
    ),
    (
        "feed.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../web/feed.js"),
    ),
    (
        "send.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../web/send.js"),
    ),
    (
        "space-grotesk.woff2",
        "font/woff2",
        include_bytes!("../web/space-grotesk.woff2"),
    ),
    (
        "hanken-grotesk.woff2",
        "font/woff2",
        include_bytes!("../web/hanken-grotesk.woff2"),
    ),
    (
        "icon.svg",
        "image/svg+xml",
        include_bytes!("../../../../assets/ntfy.svg"),
    ),
];

/// Put the content of a page into its frame, with the status bar at the bottom.
///
/// # Arguments
///
/// * `title` - Title of the page
/// * `content` - What comes above the status bar
pub fn page(title: &str, content: &Html) -> Html {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (title) }
                link rel="icon" href="/web/icon.svg";
                link rel="stylesheet" href="/web/pico.css";
                link rel="stylesheet" href="/web/style.css";
                script src="/web/script.js" {}
            }
            body {
                (content)
                footer {
                    a href="/" { "Start" }
                    a href="/documentation" { "Documentation" }
                    button #theme type="button" { "Light or dark" }
                    span { "sysntfy " (VERSION) }
                }
            }
        }
    }
}

/// Get a file that the pages need.
///
/// # Arguments
///
/// * `name` - Its name
///
/// # Returns
///
/// Its media type and content, if there is such a file
pub fn file<S>(name: S) -> Option<(&'static str, &'static [u8])>
where
    S: AsRef<str>,
{
    FILES
        .into_iter()
        .find(|(known, ..)| *known == name.as_ref())
        .map(|(_, media_type, content)| (media_type, content))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_has_the_version_and_its_files() {
        let page = page("a < b", &html! { p { "text" } }).into_string();

        assert!(page.contains("<title>a &lt; b</title>"), "{page}");
        assert!(page.contains(&format!("sysntfy {VERSION}</span></footer>")));
        for link in page.split("/web/").skip(1) {
            let name = link.split('"').next().unwrap();
            assert!(file(name).is_some(), "{name}");
        }
        assert!(file("other.js").is_none());
    }
}
