//! Picker metadata is not part of the attachment's MIME type or wire identity.
use super::SessionImage;

/// A batch remembers accepted picks without retaining the movie buffers.
#[derive(Clone, Copy)]
pub struct PickerIdentity {
    content: u64,
    source: Option<u64>,
}

impl PickerIdentity {
    /// Encoding the same movie twice can produce different bytes. Conversely,
    /// identical delivered bytes are duplicates even across different providers.
    pub fn matches(self, other: Self) -> bool {
        self.content == other.content || (self.source.is_some() && self.source == other.source)
    }
}

impl SessionImage {
    /// Only native status-0 callbacks may supply the private original-movie key.
    /// Keep history, SDK input and other MIME parameters on the strict path.
    pub fn from_picker(label: String, bytes: Vec<u8>) -> Self {
        let mut item = Self::new(label, bytes);
        if let Some((mime, key)) = item.media_type.split_once(";jcode-source=")
            && matches!(mime, "video/mp4" | "video/quicktime" | "video/webm")
            && (1..=16).contains(&key.len())
            && key.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
            && let Ok(source) = u64::from_str_radix(key, 16)
        {
            item.picker_source = Some(source);
            item.media_type.truncate(mime.len());
        }
        item
    }

    pub fn picker_identity(&self) -> PickerIdentity {
        PickerIdentity {
            content: self.id,
            source: self.picker_source,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_video_keys_are_local_and_do_not_change_wire_or_history_identity() {
        for (mime, bytes, key) in [
            (
                "video/mp4",
                b"\0\0\0\x18ftypisom".as_slice(),
                "48176208ace2f53b",
            ),
            ("video/quicktime", b"\0\0\0\x18ftypqt  ", "0"),
            ("video/webm", b"\x1a\x45\xdf\xa3", "faeedad3eb99ec"),
        ] {
            let label = format!("{mime};jcode-source={key}");
            let picked = SessionImage::from_picker(label.clone(), bytes.to_vec());
            let original = SessionImage::new(mime, bytes.to_vec());
            assert_eq!(picked.validate_attachment(), Ok(()));
            assert_eq!(picked, original);
            assert_eq!(picked.wire(), original.wire());
            assert_eq!(picked.picker_source, u64::from_str_radix(key, 16).ok());
            let (_, data) = picked.wire();
            assert_eq!(SessionImage::from_wire(mime, &data).unwrap(), picked);
            assert!(SessionImage::from_wire(&label, &data).is_none());
        }
    }

    #[test]
    fn native_video_tags_do_not_relax_attachment_validation() {
        for label in [
            "video/mp4;jcode-source=",
            "video/mp4;jcode-source=+1",
            "video/mp4;jcode-source=00000000000000001",
            "video/mp4;jcode-source=xyz",
            "video/mp4;jcode-source=1;extra=2",
            "video/mp4;codecs=h264",
            "image/jpeg;jcode-source=1",
            "video/other;jcode-source=1",
        ] {
            let item = SessionImage::from_picker(label.into(), b"\0\0\0\x18ftypisom".to_vec());
            assert!(
                item.picker_source.is_none() && item.validate_attachment().is_err(),
                "{label}"
            );
        }
        let bad = SessionImage::from_picker("video/mp4;jcode-source=1".into(), vec![0; 40]);
        assert!(bad.validate_attachment().is_err());
    }
}
