//! What goes into a prompt: text, resource links, images, audio and resources embedded whole
//! (ACP's content blocks), as plain types.
//!
//! Text and resource links go to every agent; images, audio and embedded resources only to an
//! agent that advertised it takes them ([`PromptSupport`]): a prompt holding anything else is
//! refused whole before anything is sent, and the user told which blocks
//! ([`PromptSupport::check`]).
//!
//! A prompt is checked before it is sent ([`PromptSupport::accepts`]): what ACP requires of each
//! block (a resource link's URI and name, an image's or audio's MIME type, data that is not
//! empty) and Gargouille's own limits, so that a huge paste neither fills the memory nor the
//! database: [`MAX_BLOCK_BYTES`] per block, [`MAX_PROMPT_BYTES`] per prompt.
//!
//! Binary data is shared ([`Data`]): handing a prompt to the agent and to the transcript copies no
//! payload.

use std::sync::Arc;

use super::PromptSupport;

/// The most a block may hold: its text, its data, its resource's body, with its URI, name,
/// title, description and MIME type ([`PromptContent::counted_bytes`]) (8 MiB). Models commonly
/// take images of a few MB at most; a bigger one is refused rather than sent.
pub const MAX_BLOCK_BYTES: usize = 8 * 1024 * 1024;

/// The most a prompt may hold, every block together ([`PromptContent::counted_bytes`]) (24 MiB): a few images and their
/// context. Sent as base64, it is a third larger on the wire.
pub const MAX_PROMPT_BYTES: usize = 24 * 1024 * 1024;

/// Binary data (an image, audio, a resource's body): shared, never copied when cloned. Its
/// `Debug` shows its size, not its bytes.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Data(Arc<[u8]>);

impl Data {
    /// The bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// How many bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// No bytes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Data {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Data({} bytes)", self.0.len())
    }
}

impl AsRef<[u8]> for Data {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl From<Vec<u8>> for Data {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes.into())
    }
}

impl From<&[u8]> for Data {
    fn from(bytes: &[u8]) -> Self {
        Self(bytes.into())
    }
}

impl From<Arc<[u8]>> for Data {
    fn from(bytes: Arc<[u8]>) -> Self {
        Self(bytes)
    }
}

/// A block of a prompt. A prompt is a `Vec<PromptContent>`, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptContent {
    /// Text, Markdown; a slash command (`/name input`) too. Every agent takes it.
    Text(String),
    /// A resource the agent may read itself: a file, an item's page. Every agent takes it.
    ResourceLink {
        /// Where it is: a URI with a scheme (`file:///…`, `https://…`).
        uri: String,
        /// What it is called, for people; never blank.
        name: String,
        /// Its MIME type, when known.
        mime_type: Option<String>,
        /// Its title, for display.
        title: Option<String>,
        /// What it is.
        description: Option<String>,
        /// Its size in bytes, when known.
        size: Option<u64>,
    },
    /// An image, pasted or attached: only to an agent that takes images.
    Image {
        /// Its bytes, never empty.
        data: Data,
        /// Its MIME type: `image/png`, `image/jpeg`…
        mime_type: String,
        /// Where it comes from, when it has a URI.
        uri: Option<String>,
    },
    /// Audio: only to an agent that takes audio.
    Audio {
        /// Its bytes, never empty.
        data: Data,
        /// Its MIME type: `audio/wav`, `audio/mpeg`…
        mime_type: String,
    },
    /// A resource embedded whole, as context (an item's description, a diff): only to an agent
    /// that takes embedded context.
    Resource {
        /// What it is: a URI with a scheme.
        uri: String,
        /// Its MIME type, when known.
        mime_type: Option<String>,
        /// What it holds.
        body: ResourceBody,
    },
}

/// What an embedded resource holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceBody {
    /// Text.
    Text(String),
    /// Binary data, never empty.
    Blob(Data),
}

/// What kind of block a prompt's block is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PromptKind {
    /// Text.
    Text,
    /// A resource link.
    ResourceLink,
    /// An image.
    Image,
    /// Audio.
    Audio,
    /// An embedded resource.
    Resource,
}

impl std::fmt::Display for PromptKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Text => "text",
            Self::ResourceLink => "a resource link",
            Self::Image => "an image",
            Self::Audio => "audio",
            Self::Resource => "an embedded resource",
        })
    }
}

impl PromptContent {
    /// Its kind.
    #[must_use]
    pub fn kind(&self) -> PromptKind {
        match self {
            Self::Text(_) => PromptKind::Text,
            Self::ResourceLink { .. } => PromptKind::ResourceLink,
            Self::Image { .. } => PromptKind::Image,
            Self::Audio { .. } => PromptKind::Audio,
            Self::Resource { .. } => PromptKind::Resource,
        }
    }

    /// What it holds, in bytes: its text, its data, its resource's body; nothing for a link.
    #[must_use]
    pub fn payload_bytes(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::ResourceLink { .. } => 0,
            Self::Image { data, .. } | Self::Audio { data, .. } => data.len(),
            Self::Resource { body, .. } => match body {
                ResourceBody::Text(text) => text.len(),
                ResourceBody::Blob(data) => data.len(),
            },
        }
    }

    /// What it weighs against [`MAX_BLOCK_BYTES`] and [`MAX_PROMPT_BYTES`], in bytes: its payload
    /// ([`PromptContent::payload_bytes`]) and every text it carries besides (a URI, a name, a
    /// title, a description, a MIME type), so that no part of any block is unbounded.
    #[must_use]
    pub fn counted_bytes(&self) -> usize {
        let text = |text: &Option<String>| text.as_deref().map_or(0, str::len);
        self.payload_bytes()
            + match self {
                Self::Text(_) => 0,
                Self::ResourceLink {
                    uri,
                    name,
                    mime_type,
                    title,
                    description,
                    ..
                } => uri.len() + name.len() + text(mime_type) + text(title) + text(description),
                Self::Image { mime_type, uri, .. } => mime_type.len() + text(uri),
                Self::Audio { mime_type, .. } => mime_type.len(),
                Self::Resource { uri, mime_type, .. } => uri.len() + text(mime_type),
            }
    }

    /// It without its payload, as a transcript shows it: text whole, the rest described.
    #[must_use]
    pub fn block(&self) -> PromptBlock {
        let bytes = self.payload_bytes() as u64;
        match self {
            Self::Text(text) => PromptBlock::Text(text.clone()),
            Self::ResourceLink {
                uri,
                name,
                mime_type,
                title,
                description,
                size,
            } => PromptBlock::ResourceLink {
                uri: uri.clone(),
                name: name.clone(),
                mime_type: mime_type.clone(),
                title: title.clone(),
                description: description.clone(),
                size: *size,
            },
            Self::Image { mime_type, uri, .. } => PromptBlock::Image {
                mime_type: mime_type.clone(),
                uri: uri.clone(),
                bytes,
            },
            Self::Audio { mime_type, .. } => PromptBlock::Audio {
                mime_type: mime_type.clone(),
                bytes,
            },
            Self::Resource { uri, mime_type, body } => PromptBlock::Resource {
                uri: uri.clone(),
                mime_type: mime_type.clone(),
                text: matches!(body, ResourceBody::Text(_)),
                bytes,
            },
        }
    }

    /// What ACP requires of it, and [`MAX_BLOCK_BYTES`]: why not, if it is not fit to send,
    /// whatever the agent takes. [`PromptSupport::accepts`] checks it of every block; a block
    /// made of something else (an attachment) is checked as that thing.
    #[must_use]
    pub fn problem(&self) -> Option<PromptProblem> {
        let invalid = |reason: String| Some(PromptProblem::Invalid(reason));
        let bytes = self.counted_bytes();
        if bytes > MAX_BLOCK_BYTES {
            return Some(PromptProblem::TooLarge(bytes));
        }
        match self {
            Self::Text(_) => None,
            Self::ResourceLink {
                uri,
                name,
                mime_type,
                size,
                ..
            } => {
                if let Some(problem) = uri_problem(uri) {
                    invalid(problem)
                } else if name.trim().is_empty() {
                    invalid("a resource link needs a name".into())
                } else if let Some(problem) = mime_type.as_deref().and_then(|mime| mime_problem(mime, None)) {
                    invalid(problem)
                } else if size.is_some_and(|size| i64::try_from(size).is_err()) {
                    invalid("its size is out of range".into())
                } else {
                    None
                }
            }
            Self::Image { data, mime_type, uri } => {
                if data.is_empty() {
                    invalid("an image needs data".into())
                } else if let Some(problem) = mime_problem(mime_type, Some("image")) {
                    invalid(problem)
                } else {
                    uri.as_deref().and_then(uri_problem).and_then(invalid)
                }
            }
            Self::Audio { data, mime_type } => {
                if data.is_empty() {
                    invalid("audio needs data".into())
                } else {
                    mime_problem(mime_type, Some("audio")).and_then(invalid)
                }
            }
            Self::Resource { uri, mime_type, body } => {
                if let Some(problem) = uri_problem(uri) {
                    invalid(problem)
                } else if let Some(problem) = mime_type.as_deref().and_then(|mime| mime_problem(mime, None)) {
                    invalid(problem)
                } else if matches!(body, ResourceBody::Blob(data) if data.is_empty()) {
                    invalid("a binary resource needs data".into())
                } else {
                    None
                }
            }
        }
    }
}

/// The `file:` URI of `path`, an absolute path, for a resource link: what is not a letter, a
/// digit, `-._~`, `/` or a drive's `:` is percent-encoded (a space, a `#`, a newline), each of the
/// path's separators a `/`. `None` for a relative path or one that is not UTF-8.
#[must_use]
pub fn file_uri(path: &std::path::Path) -> Option<String> {
    use std::fmt::Write as _;
    if !path.is_absolute() {
        return None;
    }
    let text = path.to_str()?;
    let mut uri = String::from("file://");
    // `C:\work` (Windows) is `file:///C:/work`.
    if !text.starts_with(std::path::MAIN_SEPARATOR) {
        uri.push('/');
    }
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                uri.push(char::from(byte));
            }
            b'\\' if std::path::MAIN_SEPARATOR == '\\' => uri.push('/'),
            byte => {
                let _ = write!(uri, "%{byte:02X}");
            }
        }
    }
    Some(uri)
}

/// The name a URI ends with, for the user: its path's last segment, percent-decoded (bytes that
/// are no UTF-8 replaced), its query and fragment left out. The name of a file a [`file_uri`] is
/// of. `None` when the path ends with a `/` or is empty.
#[must_use]
pub fn uri_name(uri: &str) -> Option<String> {
    let path = uri.split(['?', '#']).next().unwrap_or_default();
    let segment = path.rsplit('/').next().filter(|segment| !segment.is_empty())?;
    Some(String::from_utf8_lossy(&percent_decoded(segment)).into_owned())
}

/// Whether `uri` is a `file:` one: of a file, whether or not this machine has it.
#[must_use]
pub fn is_file_uri(uri: &str) -> bool {
    const SCHEME: &str = "file://";
    uri.get(..SCHEME.len())
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case(SCHEME))
}

/// The file of this machine a `file:///…` URI names, its path percent-decoded: one [`file_uri`]
/// makes, or one written by hand (a space, a `#` or a stray `%` is itself). `None` for
/// another host's (`file://host/…`, a Windows share), a path that is not absolute here or not
/// UTF-8, or any other URI.
#[must_use]
pub fn file_path(uri: &str) -> Option<std::path::PathBuf> {
    use std::path::{Component, Path, Prefix};
    let path = uri
        .get("file:///".len()..)
        .filter(|path| is_file_uri(uri) && uri.as_bytes()[7] == b'/' && !path.is_empty())?;
    let path = String::from_utf8(percent_decoded(path)).ok()?;
    // `file:///C:/work` is `C:/work` on Windows; `file:///work` is `/work` elsewhere.
    let path = if cfg!(windows) { path } else { format!("/{path}") };
    let path = Path::new(&path);
    let here = match path.components().next()? {
        Component::Prefix(prefix) => matches!(prefix.kind(), Prefix::Disk(_)),
        _ => true,
    };
    (here && path.is_absolute()).then(|| path.to_owned())
}

/// The bytes `text` percent-encodes; a stray `%` is itself.
fn percent_decoded(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = bytes
            .get(at + 1..at + 3)
            .filter(|_| bytes[at] == b'%')
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        if let Some(byte) = hex {
            decoded.push(byte);
            at += 3;
        } else {
            decoded.push(bytes[at]);
            at += 1;
        }
    }
    decoded
}

/// Why a block is not fit to send ([`PromptContent::problem`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptProblem {
    /// It is not what ACP requires: why.
    Invalid(String),
    /// It holds more than [`MAX_BLOCK_BYTES`]: how much ([`PromptContent::counted_bytes`]).
    TooLarge(usize),
}

/// What is wrong with `uri`, if anything: it needs a scheme (`file:`, `https:`) and no spaces or
/// control characters.
fn uri_problem(uri: &str) -> Option<String> {
    let Some((scheme, _)) = uri.split_once(':') else {
        return Some(format!("{uri:?} is not a URI: it has no scheme"));
    };
    let mut chars = scheme.chars();
    let scheme_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !scheme_ok {
        return Some(format!("{uri:?} is not a URI: its scheme is invalid"));
    }
    if uri.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some(format!("{uri:?} is not a URI: it holds spaces or control characters"));
    }
    None
}

/// What is wrong with `mime`, if anything: it is `type/subtype` (parameters allowed), of type
/// `top` when given.
fn mime_problem(mime: &str, top: Option<&str>) -> Option<String> {
    let essence = mime.split(';').next().unwrap_or_default().trim();
    let token = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$&-^_.+".contains(c))
    };
    match essence.split_once('/') {
        Some((kind, subtype)) if token(kind) && token(subtype) => match top {
            Some(top) if !kind.eq_ignore_ascii_case(top) => Some(format!("{mime:?} is not an {top} MIME type")),
            _ => None,
        },
        _ => Some(format!("{mime:?} is not a MIME type")),
    }
}

/// A block of a prompt the agent does not take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsupported {
    /// Its place in the prompt, from 0.
    pub index: usize,
    /// What it is.
    pub kind: PromptKind,
}

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "block {}: {}", self.index + 1, self.kind)
    }
}

/// Why a prompt is not sent. Nothing of it went to the agent, nor into the transcript.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PromptError {
    /// It holds nothing.
    #[error("the prompt is empty")]
    Empty,
    /// A block is not what ACP requires.
    #[error("block {}: {reason}", .index + 1)]
    Invalid {
        /// Its place in the prompt, from 0.
        index: usize,
        /// What is wrong.
        reason: String,
    },
    /// A block holds more than [`MAX_BLOCK_BYTES`].
    #[error("block {}: {bytes} bytes, more than the {limit} a block may hold", .index + 1)]
    BlockTooLarge {
        /// Its place in the prompt, from 0.
        index: usize,
        /// Its size.
        bytes: usize,
        /// The limit.
        limit: usize,
    },
    /// The prompt holds more than [`MAX_PROMPT_BYTES`].
    #[error("the prompt holds {bytes} bytes, more than the {limit} a prompt may hold")]
    TooLarge {
        /// Its size.
        bytes: usize,
        /// The limit.
        limit: usize,
    },
    /// The agent does not take these blocks.
    #[error("the agent does not take {}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "))]
    Unsupported(Vec<Unsupported>),
}

impl PromptSupport {
    /// Whether the agent takes blocks of `kind`: text and resource links always; images, audio
    /// and embedded resources when it advertised them.
    #[must_use]
    pub fn takes(&self, kind: PromptKind) -> bool {
        match kind {
            PromptKind::Text | PromptKind::ResourceLink => true,
            PromptKind::Image => self.image,
            PromptKind::Audio => self.audio,
            PromptKind::Resource => self.embedded_context,
        }
    }

    /// The blocks of `prompt` the agent does not take, in order: the user is told before
    /// sending. A prompt holding any is never sent.
    ///
    /// # Errors
    ///
    /// Every block the agent does not take.
    pub fn check(&self, prompt: &[PromptContent]) -> Result<(), Vec<Unsupported>> {
        let unsupported: Vec<Unsupported> = prompt
            .iter()
            .enumerate()
            .filter(|(_, block)| !self.takes(block.kind()))
            .map(|(index, block)| Unsupported {
                index,
                kind: block.kind(),
            })
            .collect();
        if unsupported.is_empty() {
            Ok(())
        } else {
            Err(unsupported)
        }
    }

    /// Whether `prompt` may be sent to the agent: not empty, each block what ACP requires and
    /// within [`MAX_BLOCK_BYTES`], all of them within [`MAX_PROMPT_BYTES`], and only blocks the
    /// agent takes ([`PromptSupport::check`]).
    ///
    /// # Errors
    ///
    /// The first problem found, in that order.
    pub fn accepts(&self, prompt: &[PromptContent]) -> Result<(), PromptError> {
        if prompt.is_empty() {
            return Err(PromptError::Empty);
        }
        let mut total = 0usize;
        for (index, block) in prompt.iter().enumerate() {
            match block.problem() {
                Some(PromptProblem::Invalid(reason)) => return Err(PromptError::Invalid { index, reason }),
                Some(PromptProblem::TooLarge(bytes)) => {
                    return Err(PromptError::BlockTooLarge {
                        index,
                        bytes,
                        limit: MAX_BLOCK_BYTES,
                    });
                }
                None => total += block.counted_bytes(),
            }
        }
        if total > MAX_PROMPT_BYTES {
            return Err(PromptError::TooLarge {
                bytes: total,
                limit: MAX_PROMPT_BYTES,
            });
        }
        self.check(prompt).map_err(PromptError::Unsupported)
    }
}

/// A block of a prompt as a transcript keeps it: text whole, the rest described without its
/// payload, which is read apart when needed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptBlock {
    /// Text.
    Text(String),
    /// A resource link, whole.
    ResourceLink {
        /// Where it is.
        uri: String,
        /// What it is called.
        name: String,
        /// Its MIME type.
        mime_type: Option<String>,
        /// Its title.
        title: Option<String>,
        /// What it is.
        description: Option<String>,
        /// Its size in bytes, as given.
        size: Option<u64>,
    },
    /// An image.
    Image {
        /// Its MIME type.
        mime_type: String,
        /// Where it comes from.
        uri: Option<String>,
        /// Its size in bytes.
        bytes: u64,
    },
    /// Audio.
    Audio {
        /// Its MIME type.
        mime_type: String,
        /// Its size in bytes.
        bytes: u64,
    },
    /// An embedded resource.
    Resource {
        /// What it is.
        uri: String,
        /// Its MIME type.
        mime_type: Option<String>,
        /// Its body is text (else binary).
        text: bool,
        /// Its body's size in bytes.
        bytes: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_files_uri_is_percent_encoded_and_checked_as_any_link() {
        let path = std::env::temp_dir().join("my work").join("a#b%c\nd.rs");
        let uri = file_uri(&path).unwrap();
        assert!(uri.starts_with("file:///"), "{uri}");
        assert!(uri.ends_with("/my%20work/a%23b%25c%0Ad.rs"), "{uri}");
        assert_eq!(uri_problem(&uri), None);
        assert_eq!(file_uri(std::path::Path::new("relative/x.rs")), None);
    }

    #[test]
    fn a_uris_name_is_its_last_segment_decoded() {
        let path = std::env::temp_dir().join("my work").join("a#b%c d.rs");
        assert_eq!(uri_name(&file_uri(&path).unwrap()).as_deref(), Some("a#b%c d.rs"));
        assert_eq!(
            uri_name("https://example.com/acme/notes.md?x=1#top").as_deref(),
            Some("notes.md")
        );
        // Bytes that are no UTF-8 shown replaced; a stray `%` as it is.
        assert_eq!(uri_name("file:///x/%FFa%2").as_deref(), Some("\u{fffd}a%2"));
        assert_eq!(uri_name("file:///dir/"), None);
        assert_eq!(uri_name(""), None);
    }

    #[test]
    fn a_files_path_is_read_back_from_its_uri_and_only_this_machines() {
        let path = std::env::temp_dir().join("my work").join("a#b%c é.png");
        assert_eq!(file_path(&file_uri(&path).unwrap()), Some(path.clone()));
        // Written by hand: nothing encoded.
        let by_hand = format!("FILE:///{}", path.display().to_string().trim_start_matches('/'));
        assert_eq!(file_path(&by_hand), Some(path));
        for other in [
            "file://host/share/a.png",
            "file:///",
            "file://",
            "file:/a.png",
            "https://example.com/a.png",
            "/a.png",
            "file:///%FF.png",
            "",
        ] {
            assert_eq!(file_path(other), None, "{other}");
        }
    }

    fn image(data: &[u8], mime: &str) -> PromptContent {
        PromptContent::Image {
            data: data.into(),
            mime_type: mime.into(),
            uri: None,
        }
    }

    fn link(uri: &str, name: &str) -> PromptContent {
        PromptContent::ResourceLink {
            uri: uri.into(),
            name: name.into(),
            mime_type: None,
            title: None,
            description: None,
            size: None,
        }
    }

    fn resource(body: ResourceBody) -> PromptContent {
        PromptContent::Resource {
            uri: "gargouille://item/1".into(),
            mime_type: Some("text/markdown".into()),
            body,
        }
    }

    const ALL: PromptSupport = PromptSupport {
        image: true,
        audio: true,
        embedded_context: true,
    };

    #[test]
    fn text_and_links_go_to_any_agent_the_rest_only_when_advertised() {
        let prompt = [
            PromptContent::Text("look".into()),
            link("file:///work/README.md", "README.md"),
            image(b"png", "image/png"),
            PromptContent::Audio {
                data: b"wav".as_slice().into(),
                mime_type: "audio/wav".into(),
            },
            resource(ResourceBody::Text("# Bug".into())),
        ];
        assert_eq!(
            PromptSupport::default().check(&prompt),
            Err(vec![
                Unsupported {
                    index: 2,
                    kind: PromptKind::Image
                },
                Unsupported {
                    index: 3,
                    kind: PromptKind::Audio
                },
                Unsupported {
                    index: 4,
                    kind: PromptKind::Resource
                },
            ])
        );
        let images = PromptSupport {
            image: true,
            ..PromptSupport::default()
        };
        assert_eq!(
            images
                .check(&prompt)
                .unwrap_err()
                .iter()
                .map(|u| u.index)
                .collect::<Vec<_>>(),
            [3, 4]
        );
        assert_eq!(ALL.check(&prompt), Ok(()));
        assert_eq!(ALL.accepts(&prompt), Ok(()));
        assert_eq!(
            PromptSupport::default().accepts(&prompt).unwrap_err().to_string(),
            "the agent does not take block 3: an image, block 4: audio, block 5: an embedded resource"
        );
    }

    #[test]
    fn what_acp_requires_of_a_block_is_checked() {
        let refused = |block: PromptContent| match ALL.accepts(&[PromptContent::Text("hi".into()), block]) {
            Err(PromptError::Invalid { index: 1, reason }) => reason,
            other => panic!("not refused: {other:?}"),
        };
        refused(link("README.md", "README.md"));
        refused(link("file:///work/my file", "README.md"));
        refused(link("1http://x", "x"));
        refused(link("https://example.com", "  "));
        refused(image(b"", "image/png"));
        refused(image(b"png", "text/plain"));
        refused(image(b"png", "png"));
        refused(PromptContent::Audio {
            data: b"".as_slice().into(),
            mime_type: "audio/wav".into(),
        });
        refused(PromptContent::Audio {
            data: b"x".as_slice().into(),
            mime_type: "image/png".into(),
        });
        refused(resource(ResourceBody::Blob(b"".as_slice().into())));
        refused(PromptContent::Resource {
            uri: "no scheme".into(),
            mime_type: None,
            body: ResourceBody::Text(String::new()),
        });
        assert_eq!(ALL.accepts(&[]), Err(PromptError::Empty));
        // Parameters and case are fine; an empty text resource too.
        assert_eq!(
            ALL.accepts(&[
                image(b"x", "IMAGE/PNG"),
                resource(ResourceBody::Text(String::new())),
                PromptContent::ResourceLink {
                    uri: "https://example.com/a?b=c#d".into(),
                    name: "a".into(),
                    mime_type: Some("text/html; charset=utf-8".into()),
                    title: None,
                    description: None,
                    size: Some(3),
                },
            ]),
            Ok(())
        );
    }

    #[test]
    fn a_block_or_a_prompt_too_large_is_refused() {
        let big = vec![0u8; MAX_BLOCK_BYTES + 1];
        assert_eq!(
            ALL.accepts(&[image(&big, "image/png")]),
            Err(PromptError::BlockTooLarge {
                index: 0,
                bytes: MAX_BLOCK_BYTES + 1 + "image/png".len(),
                limit: MAX_BLOCK_BYTES
            })
        );
        assert!(matches!(
            ALL.accepts(&[PromptContent::Text("x".repeat(MAX_BLOCK_BYTES + 1))]),
            Err(PromptError::BlockTooLarge { index: 0, .. })
        ));
        // Its MIME type counts too.
        let full = Data::from(vec![0u8; MAX_BLOCK_BYTES - "image/png".len()]);
        let block = |_| PromptContent::Image {
            data: full.clone(),
            mime_type: "image/png".into(),
            uri: None,
        };
        let at_limit: Vec<PromptContent> = (0..MAX_PROMPT_BYTES / MAX_BLOCK_BYTES).map(block).collect();
        assert_eq!(ALL.accepts(&at_limit), Ok(()));
        let mut beyond = at_limit;
        beyond.push(PromptContent::Text("x".into()));
        assert_eq!(
            ALL.accepts(&beyond),
            Err(PromptError::TooLarge {
                bytes: MAX_PROMPT_BYTES + 1,
                limit: MAX_PROMPT_BYTES
            })
        );
    }

    #[test]
    fn a_links_or_a_resources_text_counts_against_the_limits() {
        let huge = "x".repeat(MAX_BLOCK_BYTES + 1);
        let described = PromptContent::ResourceLink {
            uri: "https://example.com".into(),
            name: "example".into(),
            mime_type: None,
            title: None,
            description: Some(huge.clone()),
            size: None,
        };
        assert!(
            matches!(
                ALL.accepts(&[described]),
                Err(PromptError::BlockTooLarge { index: 0, .. })
            ),
            "a link's description"
        );
        let titled = PromptContent::ResourceLink {
            uri: format!("https://example.com/{}", "a".repeat(MAX_BLOCK_BYTES / 2)),
            name: "n".repeat(MAX_BLOCK_BYTES / 4),
            mime_type: None,
            title: Some("t".repeat(MAX_BLOCK_BYTES / 4)),
            description: None,
            size: None,
        };
        assert!(
            matches!(ALL.accepts(&[titled]), Err(PromptError::BlockTooLarge { index: 0, .. })),
            "a link's URI, name and title together"
        );
        let resource = PromptContent::Resource {
            uri: format!("gargouille://item/{}", "1".repeat(MAX_BLOCK_BYTES)),
            mime_type: None,
            body: ResourceBody::Text(String::new()),
        };
        assert!(
            matches!(
                ALL.accepts(&[resource]),
                Err(PromptError::BlockTooLarge { index: 0, .. })
            ),
            "a resource's URI"
        );
        // Links within the block limit, beyond the prompt's together.
        let link = |_| PromptContent::ResourceLink {
            uri: "https://example.com".into(),
            name: "example".into(),
            mime_type: None,
            title: None,
            description: Some("x".repeat(MAX_BLOCK_BYTES - 100)),
            size: None,
        };
        let links: Vec<PromptContent> = (0..=MAX_PROMPT_BYTES / MAX_BLOCK_BYTES).map(link).collect();
        assert!(matches!(ALL.accepts(&links), Err(PromptError::TooLarge { .. })));
        // What a transcript shows of an image is its data's size, not its metadata.
        let image = PromptContent::Image {
            data: b"12345".as_slice().into(),
            mime_type: "image/png".into(),
            uri: Some("file:///pic.png".into()),
        };
        assert!(matches!(image.block(), PromptBlock::Image { bytes: 5, .. }));
    }

    #[test]
    fn data_is_shared_and_debug_shows_its_size_only() {
        let data = Data::from(vec![1, 2, 3]);
        let copy = data.clone();
        assert!(std::ptr::eq(data.as_bytes(), copy.as_bytes()));
        assert_eq!(format!("{data:?}"), "Data(3 bytes)");
    }

    #[test]
    fn a_block_without_its_payload_says_its_size() {
        assert_eq!(
            image(b"12345", "image/png").block(),
            PromptBlock::Image {
                mime_type: "image/png".into(),
                uri: None,
                bytes: 5
            }
        );
        assert_eq!(
            resource(ResourceBody::Blob(b"ab".as_slice().into())).block(),
            PromptBlock::Resource {
                uri: "gargouille://item/1".into(),
                mime_type: Some("text/markdown".into()),
                text: false,
                bytes: 2
            }
        );
    }
}
