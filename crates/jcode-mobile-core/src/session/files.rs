//! The SDK and computer sync accept only photos and videos in `images`.
//! Carry other small files as named, lossless data in the user message. The
//! mobile transcript projects the same data back into file tiles on reload.
use super::SessionImage;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::hash::{DefaultHasher, Hash, Hasher};

// A sync command allows 100,000 UTF-16 units, including the user's message.
// Leave room for the names, JSON framing, base64 expansion and a caption.
pub const MAX_FILE_BYTES: usize = 64 * 1024;
pub const FILE_TOO_LARGE: &str = "Attach up to 64 KiB of non-media files per message.";
const MARKER: &str = "\n\n[Attached files (JSON)]\n";

impl SessionImage {
    pub fn file(name: &str, bytes: Vec<u8>) -> Self {
        // Display names from document providers are untrusted, never paths.
        let name: String = name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .trim()
            .chars()
            .filter(|c| {
                !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            .take(255)
            .collect();
        let name = match name.as_str() {
            "" | "." | ".." => "file".to_owned(),
            _ => name,
        };
        let mut hash = DefaultHasher::new();
        name.hash(&mut hash);
        bytes.hash(&mut hash);
        Self {
            id: hash.finish(),
            media_type: "application/octet-stream".into(),
            bytes: bytes.into(),
            is_reply: false,
            file_name: Some(name),
            picker_source: None,
            direct_sheet: None,
        }
    }

    pub fn file_name(&self) -> Option<&str> {
        self.file_name.as_deref()
    }

    pub fn is_photo(&self) -> bool {
        self.file_name.is_none() && !self.is_video()
    }
}

pub fn validate_file_budget(items: &[SessionImage]) -> Result<(), &'static str> {
    let mut remaining = MAX_FILE_BYTES;
    for item in items.iter().filter(|item| item.file_name.is_some()) {
        remaining = remaining
            .checked_sub(item.bytes.len())
            .ok_or(FILE_TOO_LARGE)?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum File {
    Text { name: String, text: String },
    Binary { name: String, base64: String },
}

impl File {
    fn encode(name: &str, bytes: &[u8]) -> Self {
        // Prefer readable source text unless JSON escaping would exceed the
        // same budget as binary data. Never substitute lossy Unicode.
        if let Ok(text) = std::str::from_utf8(bytes)
            && !text.contains('\0')
            && serde_json::to_string(text).unwrap().len() <= bytes.len().div_ceil(3) * 4 + 2
        {
            return Self::Text {
                name: name.into(),
                text: text.into(),
            };
        }
        Self::Binary {
            name: name.into(),
            base64: STANDARD.encode(bytes),
        }
    }

    fn decode(self) -> Option<SessionImage> {
        let (name, bytes) = match self {
            Self::Text { name, text } => (name, text.into_bytes()),
            Self::Binary { name, base64 } => (name, STANDARD.decode(base64).ok()?),
        };
        Some(SessionImage::file(&name, bytes))
    }
}

/// Shared by direct sends, queued follow-ups and computer messages. Never
/// send a partial message when an attachment cannot be carried.
pub(crate) fn prepare_attachments(
    text: &mut String,
    items: &[SessionImage],
) -> Result<Vec<(String, String)>, &'static str> {
    validate_file_budget(items)?;
    for item in items {
        item.validate_attachment()?;
    }
    let files: Vec<_> = items
        .iter()
        .filter_map(|item| Some(File::encode(item.file_name()?, &item.bytes)))
        .collect();
    if !files.is_empty() {
        if text.trim().is_empty() {
            *text = "File attached.".into();
        }
        text.push_str(MARKER);
        text.push_str(&serde_json::to_string(&files).unwrap());
    }
    Ok(items
        .iter()
        .filter(|item| item.file_name.is_none())
        .map(SessionImage::wire)
        .collect())
}

/// Only called for human prompts. A quoted marker or malformed payload is
/// ordinary text, never a partially decoded attachment or an instruction.
pub(super) fn restore(text: &mut String, items: &mut Vec<SessionImage>) {
    let Some((caption, json)) = text.rsplit_once(MARKER) else {
        return;
    };
    if caption.is_empty() || json.len() > 100_000 {
        return;
    }
    let Ok(files) = serde_json::from_str::<Vec<File>>(json) else {
        return;
    };
    if files.is_empty() || items.len() + files.len() > 4 {
        return;
    }
    let Some(files) = files
        .into_iter()
        .map(File::decode)
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    if validate_file_budget(&files).is_err() {
        return;
    }
    text.truncate(caption.len());
    text.shrink_to_fit();
    items.extend(files);
}
