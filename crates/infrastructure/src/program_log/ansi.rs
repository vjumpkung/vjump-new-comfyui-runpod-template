//! Strip terminal control sequences before decoding and redacting the text.

#[derive(Default)]
pub(super) enum Ansi {
    #[default]
    Text,
    Escape,
    EscapeIntermediate,
    Csi,
    ControlString {
        osc: bool,
        escaped: bool,
    },
}

impl Ansi {
    /// Byte-wise filtering handles escape sequences fragmented across file reads.
    pub(super) fn keep(&mut self, byte: u8) -> bool {
        if matches!(byte, b'\r' | b'\n') {
            *self = Self::Text;
            return true;
        }

        *self = match *self {
            Self::Text if byte == 0x1b => Self::Escape,
            Self::Text => return true,
            Self::Escape => match byte {
                b'[' => Self::Csi,
                b']' => Self::ControlString {
                    osc: true,
                    escaped: false,
                },
                b'P' | b'X' | b'^' | b'_' => Self::ControlString {
                    osc: false,
                    escaped: false,
                },
                0x20..=0x2f => Self::EscapeIntermediate,
                0x1b => Self::Escape,
                _ => Self::Text,
            },
            Self::EscapeIntermediate => match byte {
                0x20..=0x2f => Self::EscapeIntermediate,
                0x1b => Self::Escape,
                _ => Self::Text,
            },
            Self::Csi => match byte {
                0x40..=0x7e => Self::Text,
                0x1b => Self::Escape,
                _ => Self::Csi,
            },
            Self::ControlString { osc, escaped } => {
                if (escaped && byte == b'\\') || (osc && byte == 0x07) {
                    Self::Text
                } else {
                    Self::ControlString {
                        osc,
                        escaped: byte == 0x1b,
                    }
                }
            }
        };
        false
    }
}
