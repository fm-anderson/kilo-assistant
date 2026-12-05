//! Inline formatting for Signal's UTF-16 text style ranges.

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Bold,
    Italic,
    Strike,
    DoubleStrike,
    Monospace,
}

impl Style {
    fn from_marker(marker: &str) -> Option<Self> {
        match marker {
            "**" => Some(Self::Bold),
            "*" => Some(Self::Italic),
            "~" => Some(Self::Strike),
            "~~" => Some(Self::DoubleStrike),
            "`" => Some(Self::Monospace),
            _ => None,
        }
    }

    fn signal_name(self) -> &'static str {
        match self {
            Self::Bold => "BOLD",
            Self::Italic => "ITALIC",
            Self::Strike | Self::DoubleStrike => "STRIKETHROUGH",
            Self::Monospace => "MONOSPACE",
        }
    }
}

struct Marker {
    start: usize,
    end: usize,
    escaped: bool,
    style: Option<Style>,
    closing: Option<usize>,
}

fn markers(line: &str) -> Vec<Marker> {
    let bytes = line.as_bytes();
    let mut markers = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        if !matches!(bytes[start], b'*' | b'~' | b'`') {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while bytes.get(end) == Some(&bytes[start]) {
            end += 1;
        }
        let escaped = !bytes[..start]
            .iter()
            .rev()
            .take_while(|&&byte| byte == b'\\')
            .count()
            .is_multiple_of(2);
        markers.push(Marker {
            start,
            end,
            escaped,
            style: if escaped {
                None
            } else {
                Style::from_marker(&line[start..end])
            },
            closing: None,
        });
        start = end;
    }

    let mut next_close = [None; 5];
    for (index, marker) in markers.iter_mut().enumerate().rev() {
        let Some(style) = marker.style else {
            continue;
        };
        let before = line[..marker.start].chars().next_back();
        let after = line[marker.end..].chars().next();
        let monospace = style == Style::Monospace;
        if after.is_some_and(|ch| !ch.is_whitespace())
            && (monospace || before.is_none_or(|ch| !ch.is_alphanumeric()))
        {
            marker.closing = next_close[style as usize];
        }
        if before.is_some_and(|ch| !ch.is_whitespace())
            && (monospace || after.is_none_or(|ch| !ch.is_alphanumeric()))
        {
            next_close[style as usize] = Some(index);
        }
    }
    markers
}

/// Convert supported inline markers to native Signal styles.
pub(super) fn format_text(input: &str) -> (String, Vec<String>) {
    let mut text = String::with_capacity(input.len());
    let mut styles = Vec::new();
    let mut offset = 0;

    for line in input.split_inclusive('\n') {
        let markers = markers(line);
        let mut cursor = 0;
        let mut index = 0;
        while let Some(marker) = markers.get(index) {
            if marker.escaped {
                // Remove a backslash used to escape the marker run.
                append(&mut text, &mut offset, &line[cursor..marker.start - 1]);
                append(&mut text, &mut offset, &line[marker.start..marker.end]);
                cursor = marker.end;
            } else if let (Some(style), Some(closing)) = (marker.style, marker.closing) {
                let close = &markers[closing];
                append(&mut text, &mut offset, &line[cursor..marker.start]);
                let start = offset;
                let mut inner_cursor = marker.end;
                if style != Style::Monospace {
                    for inner in &markers[index + 1..closing] {
                        if inner.escaped {
                            append(&mut text, &mut offset, &line[inner_cursor..inner.start - 1]);
                            append(&mut text, &mut offset, &line[inner.start..inner.end]);
                            inner_cursor = inner.end;
                        }
                    }
                }
                append(&mut text, &mut offset, &line[inner_cursor..close.start]);
                let length = offset - start;
                styles.push(format!("{start}:{length}:{}", style.signal_name()));
                cursor = close.end;
                index = closing + 1;
                continue;
            }
            index += 1;
        }
        append(&mut text, &mut offset, &line[cursor..]);
    }

    (text, styles)
}

fn append(text: &mut String, offset: &mut usize, value: &str) {
    text.push_str(value);
    *offset += value.encode_utf16().count();
}
