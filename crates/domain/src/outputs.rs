//! Media kinds supported by the output gallery.

/// The display and preview behavior for a file in the outputs directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    /// A raster image.
    Image,
    /// A video file.
    Video,
    /// An audio file.
    Audio,
    /// A file which can be downloaded.
    Other,
}

impl MediaKind {
    /// Classifies a filename and supplies the media type permitted for inline display.
    pub fn classify(name: &str) -> (Self, &'static str) {
        let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
        match extension.to_ascii_lowercase().as_str() {
            "png" | "apng" => (Self::Image, "image/png"),
            "jpg" | "jpeg" => (Self::Image, "image/jpeg"),
            "gif" => (Self::Image, "image/gif"),
            "webp" => (Self::Image, "image/webp"),
            "bmp" => (Self::Image, "image/bmp"),
            "avif" => (Self::Image, "image/avif"),
            "tiff" | "tif" => (Self::Image, "image/tiff"),
            "mp4" | "m4v" => (Self::Video, "video/mp4"),
            "webm" => (Self::Video, "video/webm"),
            "mov" => (Self::Video, "video/quicktime"),
            "mkv" => (Self::Video, "video/x-matroska"),
            "avi" => (Self::Video, "video/x-msvideo"),
            "mp3" => (Self::Audio, "audio/mpeg"),
            "wav" => (Self::Audio, "audio/wav"),
            "m4a" => (Self::Audio, "audio/mp4"),
            "ogg" | "oga" | "opus" => (Self::Audio, "audio/ogg"),
            "flac" => (Self::Audio, "audio/flac"),
            _ => (Self::Other, "application/octet-stream"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_recognized_raster_and_media_formats_are_served_inline() {
        for (name, kind, content_type) in [
            ("IMAGE.PNG", MediaKind::Image, "image/png"),
            ("image.jpg", MediaKind::Image, "image/jpeg"),
            ("image.gif", MediaKind::Image, "image/gif"),
            ("image.webp", MediaKind::Image, "image/webp"),
            ("image.bmp", MediaKind::Image, "image/bmp"),
            ("image.avif", MediaKind::Image, "image/avif"),
            ("image.tiff", MediaKind::Image, "image/tiff"),
            ("movie.mp4", MediaKind::Video, "video/mp4"),
            ("movie.webm", MediaKind::Video, "video/webm"),
            ("movie.mov", MediaKind::Video, "video/quicktime"),
            ("movie.mkv", MediaKind::Video, "video/x-matroska"),
            ("movie.avi", MediaKind::Video, "video/x-msvideo"),
            ("sound.mp3", MediaKind::Audio, "audio/mpeg"),
            ("sound.wav", MediaKind::Audio, "audio/wav"),
            ("sound.m4a", MediaKind::Audio, "audio/mp4"),
            ("sound.ogg", MediaKind::Audio, "audio/ogg"),
            ("sound.flac", MediaKind::Audio, "audio/flac"),
            ("preview.svg", MediaKind::Other, "application/octet-stream"),
            ("preview.html", MediaKind::Other, "application/octet-stream"),
            ("no_extension", MediaKind::Other, "application/octet-stream"),
        ] {
            assert_eq!(MediaKind::classify(name), (kind, content_type));
        }
    }
}
