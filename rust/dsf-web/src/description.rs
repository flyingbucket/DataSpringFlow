//! Render only the description registered for the selected dataset. The browser
//! never supplies a filesystem path, including for images in the document.
use base64::{Engine, engine::general_purpose::STANDARD};
use percent_encoding::percent_decode_str;
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd, html};
use rustix::fs::{Mode, OFlags, open, openat};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path};

const MAX_SOURCE: usize = 512 * 1024;
const MAX_IMAGES: usize = 4 * 1024 * 1024;
const EMPTY: &str = "No description yet.";
const UNAVAILABLE: &str = "The description file is missing or unreadable.";
const TOO_LARGE: &str = "The description exceeds the 512 KiB preview limit.";
const READ: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NONBLOCK)
    .union(OFlags::NOFOLLOW);

pub type Preview = Result<String, &'static str>;

fn read_regular(file: File, limit: usize) -> Result<Vec<u8>, &'static str> {
    let meta = file.metadata().map_err(|_| UNAVAILABLE)?;
    if !meta.is_file() {
        return Err(UNAVAILABLE);
    }
    if meta.len() > limit as u64 {
        return Err(TOO_LARGE);
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UNAVAILABLE)?;
    if bytes.len() > limit {
        return Err(TOO_LARGE);
    }
    Ok(bytes)
}

/// The text of a description as written, for searching. `None` when the file
/// is not a Markdown or text file this server would preview.
pub(crate) fn text(path: &Path) -> Option<String> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(extension.as_str(), "md" | "markdown" | "mdown" | "txt") {
        return None;
    }
    let file = open(path, READ, Mode::empty()).ok()?;
    String::from_utf8(read_regular(file.into(), MAX_SOURCE).ok()?).ok()
}

pub fn load(path: &Path, id: &str) -> Preview {
    if path.as_os_str().is_empty() {
        return Err(EMPTY);
    }
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if !matches!(
        extension.to_ascii_lowercase().as_str(),
        "md" | "markdown" | "mdown" | "txt"
    ) {
        return Err("Preview is available for Markdown and text files.");
    }
    let file = open(path, READ, Mode::empty()).map_err(|_| UNAVAILABLE)?;
    let bytes = read_regular(file.into(), MAX_SOURCE)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "The description is not valid UTF-8.")?;
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty()
        || text.trim() == format!("# {id}\n\n<!-- TODO: add dataset description -->")
    {
        return Err(EMPTY);
    }
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    render(text, dir)
}

// Walk relative paths one directory handle at a time. NOFOLLOW also applies
// to intermediate components so a symlink cannot escape the document folder.
fn local_image(dir: &Path, url: &str, remaining: &mut usize) -> Option<String> {
    if *remaining == 0 || url.contains(':') {
        return None;
    }
    let decoded = percent_decode_str(url).decode_utf8().ok()?;
    let path = Path::new(decoded.as_ref());
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") {
        return None;
    }
    let mut parts = path.components().peekable();
    let mut parent = open(dir, READ | OFlags::DIRECTORY, Mode::empty()).ok()?;
    while let Some(part) = parts.next() {
        let name = match part {
            Component::CurDir => continue,
            Component::Normal(name) => name,
            _ => return None,
        };
        if parts.peek().is_some() {
            parent = openat(&parent, name, READ | OFlags::DIRECTORY, Mode::empty()).ok()?;
            continue;
        }
        let fd = openat(&parent, name, READ, Mode::empty()).ok()?;
        let bytes = read_regular(fd.into(), *remaining).ok()?;
        *remaining -= bytes.len();
        let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            "image/jpeg"
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            "image/gif"
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            "image/webp"
        } else {
            return None;
        };
        return Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)));
    }
    None
}

fn web_url(url: &str) -> bool {
    url.split_once("://").is_some_and(|(scheme, host)| {
        !host.is_empty()
            && (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
    })
}

// Limit expanded HTML as well as source bytes (e.g. repeated reference links).
struct Output(String);
impl std::fmt::Write for Output {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        if self.0.len() + s.len() > 8 * 1024 * 1024 {
            return Err(std::fmt::Error);
        }
        self.0.push_str(s);
        Ok(())
    }
}

fn render(text: &str, dir: &Path) -> Preview {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut image_budget = MAX_IMAGES;
    // Bound filesystem work even for missing or empty files.
    let mut image_slots = 64;
    let mut wrappers = Vec::new();
    // Only pulldown-cmark generates markup. Raw HTML becomes escaped text,
    // and blocked link/image wrappers leave their readable label behind.
    let events = Parser::new_ext(text, options).filter_map(|mut event| {
        match &mut event {
            Event::Html(raw) | Event::InlineHtml(raw) => {
                if raw.trim().starts_with("<!--") && raw.trim().ends_with("-->") {
                    return None;
                }
                return Some(Event::Text(raw.clone()));
            }
            Event::Start(Tag::Link {
                dest_url,
                link_type,
                ..
            }) => {
                let allowed = web_url(dest_url)
                    || dest_url.starts_with('#')
                    || dest_url.starts_with("mailto:")
                    || *link_type == LinkType::Email;
                wrappers.push(allowed);
                if !allowed {
                    return None;
                }
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                if !web_url(dest_url) {
                    let src = if image_slots > 0 {
                        image_slots -= 1;
                        local_image(dir, dest_url, &mut image_budget)
                    } else {
                        None
                    };
                    let Some(src) = src else {
                        wrappers.push(false);
                        return Some(Event::Text("Image unavailable: ".into()));
                    };
                    *dest_url = src.into();
                }
                wrappers.push(true);
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                return wrappers.pop()?.then_some(event);
            }
            _ => {}
        }
        Some(event)
    });
    let mut output = Output(String::new());
    html::write_html_fmt(&mut output, events)
        .map_err(|_| "Rendered description is too large to preview.")?;
    if output.0.trim().is_empty() {
        Err(EMPTY)
    } else {
        Ok(output.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};
    use tempfile::tempdir;

    #[test]
    fn renders_markdown_and_rereads_edited_files() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("README.MD");
        fs::write(
            &path,
            "# 示例\n\n- **train**\n\n|x|y|\n|-|-|\n|1|2|\n\n```python\nx < 3\n```\n",
        )
        .unwrap();
        let html = load(&path, "sample@v1").unwrap();
        for token in [
            "<h1>示例</h1>",
            "<li><strong>train</strong>",
            "<table>",
            "language-python",
            "x &lt; 3",
        ] {
            assert!(html.contains(token), "{html}");
        }
        fs::write(&path, "New text").unwrap();
        assert_eq!(load(&path, "sample@v1").unwrap().trim(), "<p>New text</p>");
    }

    #[test]
    fn escapes_html_and_blocks_unsafe_destinations() {
        let text = r#"<script>alert(1)</script>

[a](JaVaScRiPt:alert(1)) [b](javascript&#58;alert) [c](file:///etc/passwd)
![x](data:text/html,foo) **<img src=x onerror=alert(1)>**
[guide](https://example.org/guide) ![plot](https://example.org/plot.png)"#;
        let html = render(text, Path::new(".")).unwrap();
        assert!(!html.contains("<script") && !html.contains("<img src=x"));
        assert_eq!(html.matches("href=").count(), 1);
        assert_eq!(html.matches("<img ").count(), 1);
        assert!(html.contains("href=\"https://example.org/guide\""));
        assert!(html.contains("src=\"https://example.org/plot.png\""));
    }

    #[test]
    fn missing_empty_placeholder_and_oversize_do_not_break_the_panel() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("data.md");
        assert_eq!(load(&path, "a@v1"), Err(UNAVAILABLE));
        for text in ["  \n", "# a@v1\n\n<!-- TODO: add dataset description -->\n"] {
            fs::write(&path, text).unwrap();
            assert_eq!(load(&path, "a@v1"), Err(EMPTY));
        }
        fs::write(&path, [0xff]).unwrap();
        assert!(load(&path, "a@v1").unwrap_err().contains("UTF-8"));
        File::create(&path)
            .unwrap()
            .set_len(MAX_SOURCE as u64 + 1)
            .unwrap();
        assert_eq!(load(&path, "a@v1"), Err(TOO_LARGE));
        symlink(&path, tmp.path().join("link.md")).unwrap();
        assert_eq!(load(&tmp.path().join("link.md"), "a@v1"), Err(UNAVAILABLE));
    }

    #[test]
    fn only_inlines_bounded_raster_images_beneath_the_description_folder() {
        let tmp = tempdir().unwrap();
        let dir = tmp.path().join("docs");
        fs::create_dir_all(dir.join("media")).unwrap();
        let png = b"\x89PNG\r\n\x1a\n";
        fs::write(dir.join("media/chart 1.png"), png).unwrap();
        fs::write(tmp.path().join("outside.png"), png).unwrap();
        fs::write(dir.join("text.png"), "not a raster image").unwrap();
        symlink(tmp.path(), dir.join("escape")).unwrap();
        symlink(tmp.path().join("outside.png"), dir.join("link.png")).unwrap();
        let html = render("![chart](./media/chart%201.png)", &dir).unwrap();
        assert!(
            html.contains("src=\"data:image/png;base64,") && html.contains("alt=\"chart\""),
            "{html}"
        );
        let mut budget = png.len() - 1;
        assert!(local_image(&dir, "media/chart%201.png", &mut budget).is_none());
        for url in [
            "../outside.png",
            "%2e%2e/outside.png",
            "escape/outside.png",
            "link.png",
            "text.png",
        ] {
            let mut remaining = MAX_IMAGES;
            assert!(local_image(&dir, url, &mut remaining).is_none(), "{url}");
        }
    }
}
