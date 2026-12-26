//! The Swivly engine: a small page renderer built from scratch.
//!
//! It has its own HTML parser, CSS parser, layout code, and painter.
//! It does not use a webview or any other browser engine. Text measuring and
//! font glyph drawing use the system text functions, like every browser does.

#[cfg(windows)]
use windows_sys::Win32::Foundation::SIZE;
#[cfg(windows)]
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, DeleteObject, FillRect, GetTextExtentPoint32W, SelectObject,
    SetBkMode, SetTextColor, TextOutW, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, FF_DONTCARE, HBRUSH, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, TRANSPARENT,
};

use std::collections::HashMap;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// A draw command from the layout pass. Coordinates are CSS pixels.
pub enum Draw {
    Rect { x: f64, y: f64, w: f64, h: f64, color: u32 },
    Text { x: f64, y: f64, text: String, size: f64, bold: bool, italic: bool, color: u32 },
}

pub struct LinkBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub href: String,
}

pub struct Layout {
    pub cmds: Vec<Draw>,
    pub links: Vec<LinkBox>,
    pub height: f64,
    pub bg: u32,
    pub title: String,
}

// ---------------------------------------------------------------------------
// Colors
// ---------------------------------------------------------------------------

fn parse_color(value: &str) -> Option<u32> {
    let v = value.trim().to_ascii_lowercase();
    if let Some(hex) = v.strip_prefix('#') {
        if hex.len() == 3 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()?;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()?;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()?;
            return Some(((r * 17) as u32) << 16 | ((g * 17) as u32) << 8 | (b * 17) as u32);
        }
        if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return u32::from_str_radix(hex, 16).ok();
        }
        return None;
    }
    if let Some(inner) = v.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<u32> = inner
            .split(',')
            .filter_map(|p| p.trim().parse::<f64>().ok())
            .map(|p| p.clamp(0.0, 255.0) as u32)
            .collect();
        if parts.len() == 3 {
            return Some(parts[0] << 16 | parts[1] << 8 | parts[2]);
        }
        return None;
    }
    let named = match v.as_str() {
        "black" => 0x000000,
        "white" => 0xffffff,
        "whitesmoke" => 0xf5f5f5,
        "red" => 0xff0000,
        "green" => 0x008000,
        "darkgreen" => 0x006400,
        "blue" => 0x0000ff,
        "darkblue" => 0x00008b,
        "yellow" => 0xffff00,
        "gold" => 0xffd700,
        "orange" => 0xffa500,
        "orangered" => 0xff4500,
        "purple" => 0x800080,
        "violet" => 0xee82ee,
        "indigo" => 0x4b0082,
        "rebeccapurple" => 0x663399,
        "gray" | "grey" => 0x808080,
        "darkgray" | "darkgrey" => 0xa9a9a9,
        "dimgray" | "dimgrey" => 0x696969,
        "silver" => 0xc0c0c0,
        "lightgray" | "lightgrey" => 0xd3d3d3,
        "slategray" | "slategrey" => 0x708090,
        "maroon" => 0x800000,
        "darkred" => 0x8b0000,
        "crimson" => 0xdc143c,
        "tomato" => 0xff6347,
        "coral" => 0xff7f50,
        "pink" => 0xffc0cb,
        "brown" => 0xa52a2a,
        "navy" => 0x000080,
        "royalblue" => 0x4169e1,
        "steelblue" => 0x4682b4,
        "skyblue" => 0x87ceeb,
        "lightblue" => 0xadd8e6,
        "teal" => 0x008080,
        "olive" => 0x808000,
        "lime" => 0x00ff00,
        "aqua" | "cyan" => 0x00ffff,
        "fuchsia" | "magenta" => 0xff00ff,
        "seagreen" => 0x2e8b57,
        _ => return None,
    };
    Some(named)
}

// ---------------------------------------------------------------------------
// Styles
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Style {
    color: u32,
    bg: Option<u32>,
    font_size: f64,
    bold: bool,
    italic: bool,
    underline: bool,
    align: u8,
    display_none: bool,
    is_block: bool,
    mt: f64,
    mr: f64,
    mb: f64,
    ml: f64,
    pt: f64,
    pr: f64,
    pb: f64,
    pl: f64,
    border_w: f64,
    border_color: u32,
    border_top: bool,
    border_right: bool,
    border_bottom: bool,
    border_left: bool,
    max_width: f64,
    ml_auto: bool,
    mr_auto: bool,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            color: 0x000000,
            bg: None,
            font_size: 16.0,
            bold: false,
            italic: false,
            underline: false,
            align: 0,
            display_none: false,
            is_block: false,
            mt: 0.0,
            mr: 0.0,
            mb: 0.0,
            ml: 0.0,
            pt: 0.0,
            pr: 0.0,
            pb: 0.0,
            pl: 0.0,
            border_w: 0.0,
            border_color: 0x888888,
            border_top: true,
            border_right: true,
            border_bottom: true,
            border_left: true,
            max_width: 0.0,
            ml_auto: false,
            mr_auto: false,
        }
    }
}

fn parse_len(v: &str, base: f64) -> Option<f64> {
    let v = v.trim().to_ascii_lowercase();
    if v == "auto" || v.is_empty() {
        return None;
    }
    if v == "thin" {
        return Some(1.0);
    }
    if v == "medium" {
        return Some(3.0);
    }
    if v == "thick" {
        return Some(5.0);
    }
    let (num, unit) = if let Some(n) = v.strip_suffix("px") {
        (n, "px")
    } else if let Some(n) = v.strip_suffix("rem") {
        (n, "rem")
    } else if let Some(n) = v.strip_suffix("em") {
        (n, "em")
    } else if let Some(n) = v.strip_suffix('%') {
        (n, "%")
    } else if let Some(n) = v.strip_suffix("pt") {
        (n, "pt")
    } else {
        (v.as_str(), "px")
    };
    let n: f64 = num.trim().parse().ok()?;
    Some(match unit {
        "px" => n,
        "em" => n * base,
        "rem" => n * 16.0,
        "%" => n / 100.0 * base,
        "pt" => n * 1.333,
        _ => n,
    })
}

fn parse_decls(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in body.split(';') {
        let Some((name, value)) = part.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().trim_end_matches("!important").trim().to_string();
        if name.is_empty() || value.is_empty() {
            continue;
        }
        out.push((name, value));
    }
    out
}

fn expand_box(style: &mut Style, top: u32, value: &str, base: f64) {
    let tokens: Vec<&str> = value.split_whitespace().collect();
    if tokens.is_empty() {
        return;
    }
    let pick = |i: usize| -> &str {
        match tokens.len() {
            1 => tokens[0],
            2 => tokens[i % 2],
            3 => match i {
                0 => tokens[0],
                2 => tokens[2],
                _ => tokens[1],
            },
            _ => tokens[i.min(3)],
        }
    };
    for k in 0..4 {
        let raw = pick(k);
        // "auto" only means something for the left and right margins.
        if top == 0 && (k == 1 || k == 3) {
            if raw.eq_ignore_ascii_case("auto") {
                if k == 1 {
                    style.mr_auto = true;
                    style.mr = 0.0;
                } else {
                    style.ml_auto = true;
                    style.ml = 0.0;
                }
                continue;
            } else if k == 1 {
                style.mr_auto = false;
            } else {
                style.ml_auto = false;
            }
        }
        if let Some(v) = parse_len(raw, base) {
            match (top, k) {
                (0, 0) => style.mt = v,
                (0, 1) => style.mr = v,
                (0, 2) => style.mb = v,
                (0, 3) => style.ml = v,
                (1, 0) => style.pt = v,
                (1, 1) => style.pr = v,
                (1, 2) => style.pb = v,
                (1, 3) => style.pl = v,
                _ => {}
            }
        }
    }
}

fn apply_decl(style: &mut Style, parent: &Style, prop: &str, value: &str) {
    let v = value.trim();
    let low = v.to_ascii_lowercase();
    match prop {
        "color" => {
            if low == "inherit" {
                style.color = parent.color;
            } else if let Some(c) = parse_color(&low) {
                style.color = c;
            }
        }
        "background" | "background-color" => {
            if low == "none" || low == "transparent" {
                style.bg = None;
            } else if let Some(c) = parse_color(&low) {
                style.bg = Some(c);
            }
        }
        "font-size" => {
            let size = match low.as_str() {
                "small" => Some(13.0),
                "medium" => Some(16.0),
                "large" => Some(18.0),
                "x-large" => Some(24.0),
                "xx-large" => Some(32.0),
                "smaller" => Some(parent.font_size * 0.83),
                "larger" => Some(parent.font_size * 1.2),
                _ => parse_len(&low, parent.font_size),
            };
            if let Some(size) = size {
                style.font_size = size.clamp(6.0, 120.0);
            }
        }
        "font-weight" => {
            if low == "bold" || low == "bolder" {
                style.bold = true;
            } else if low == "normal" || low == "lighter" {
                style.bold = false;
            } else if let Ok(n) = low.parse::<u32>() {
                style.bold = n >= 600;
            }
        }
        "font-style" => {
            style.italic = low == "italic" || low == "oblique";
        }
        "text-decoration" | "text-decoration-line" => {
            if low.contains("underline") {
                style.underline = true;
            } else if low == "none" {
                style.underline = false;
            }
        }
        "text-align" => {
            style.align = match low.as_str() {
                "center" => 1,
                "right" => 2,
                _ => 0,
            };
        }
        "display" => match low.as_str() {
            "none" => style.display_none = true,
            "block" | "flex" | "grid" | "list-item" | "table" | "flow-root" => {
                style.display_none = false;
                style.is_block = true;
            }
            _ => style.display_none = false,
        },
        "margin" => expand_box(style, 0, &low, style.font_size),
        "padding" => expand_box(style, 1, &low, style.font_size),
        "margin-top" => {
            if let Some(n) = parse_len(&low, style.font_size) {
                style.mt = n;
            }
        }
        "margin-bottom" => {
            if let Some(n) = parse_len(&low, style.font_size) {
                style.mb = n;
            }
        }
        "margin-left" => {
            if low == "auto" {
                style.ml_auto = true;
                style.ml = 0.0;
            } else if let Some(n) = parse_len(&low, style.font_size) {
                style.ml = n;
                style.ml_auto = false;
            }
        }
        "margin-right" => {
            if low == "auto" {
                style.mr_auto = true;
                style.mr = 0.0;
            } else if let Some(n) = parse_len(&low, style.font_size) {
                style.mr = n;
                style.mr_auto = false;
            }
        }
        "max-width" => {
            if low != "none" {
                if let Some(n) = parse_len(&low, style.font_size) {
                    style.max_width = n.max(0.0);
                }
            }
        }
        "padding-top" => {
            if let Some(n) = parse_len(&low, style.font_size) {
                style.pt = n;
            }
        }
        "padding-right" => {
            if let Some(n) = parse_len(&low, style.font_size) {
                style.pr = n;
            }
        }
        "padding-bottom" => {
            if let Some(n) = parse_len(&low, style.font_size) {
                style.pb = n;
            }
        }
        "padding-left" => {
            if let Some(n) = parse_len(&low, style.font_size) {
                style.pl = n;
            }
        }
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left" | "border-width"
        | "border-style" | "border-color" => {
            let mut width: Option<f64> = None;
            let mut color: Option<u32> = None;
            let mut hidden = false;
            for token in low.split_whitespace() {
                match token {
                    "none" | "hidden" => hidden = true,
                    "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset"
                    | "outset" => {}
                    "transparent" => hidden = true,
                    "thin" => width = Some(1.0),
                    "medium" => width = Some(3.0),
                    "thick" => width = Some(5.0),
                    _ => {
                        if let Some(c) = parse_color(token) {
                            color = Some(c);
                        } else if let Some(n) = parse_len(token, style.font_size) {
                            width = Some(n);
                        }
                    }
                }
            }
            // Set the sides this property touches.
            let side = if prop.starts_with("border-top") {
                1u8
            } else if prop.starts_with("border-right") {
                2
            } else if prop.starts_with("border-bottom") {
                4
            } else if prop.starts_with("border-left") {
                8
            } else {
                15
            };
            style.border_top = side & 1 != 0;
            style.border_right = side & 2 != 0;
            style.border_bottom = side & 4 != 0;
            style.border_left = side & 8 != 0;
            if hidden {
                style.border_w = 0.0;
            } else {
                if let Some(w) = width {
                    style.border_w = w;
                }
                if let Some(c) = color {
                    style.border_color = c;
                }
                if style.border_w == 0.0 && width.is_none() {
                    style.border_w = 1.0;
                }
            }
        }
        _ => {}
    }
}

fn base_style(tag: &str, parent: &Style) -> Style {
    let mut s = Style::default();
    s.color = parent.color;
    s.font_size = parent.font_size;
    s.bold = parent.bold;
    s.italic = parent.italic;
    s.align = parent.align;

    match tag {
        "html" | "body" | "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "li"
        | "blockquote" | "pre" | "hr" | "center" | "section" | "article" | "header" | "footer"
        | "nav" | "main" | "form" | "figure" | "figcaption" | "dl" | "dt" | "dd" | "table"
        | "fieldset" | "legend" | "address" | "details" | "summary" => s.is_block = true,
        "head" | "style" | "script" | "title" | "meta" | "link" | "noscript" | "template" => {
            s.display_none = true
        }
        _ => {}
    }

    match tag {
        "body" => {
            s.mt = 8.0;
            s.mr = 8.0;
            s.mb = 8.0;
            s.ml = 8.0;
        }
        "h1" => {
            s.font_size = parent.font_size * 2.0;
            s.bold = true;
            s.mt = s.font_size * 0.67;
            s.mb = s.font_size * 0.67;
        }
        "h2" => {
            s.font_size = parent.font_size * 1.5;
            s.bold = true;
            s.mt = s.font_size * 0.83;
            s.mb = s.font_size * 0.83;
        }
        "h3" => {
            s.font_size = parent.font_size * 1.17;
            s.bold = true;
            s.mt = s.font_size * 1.0;
            s.mb = s.font_size * 1.0;
        }
        "h4" => {
            s.bold = true;
            s.mt = s.font_size * 1.33;
            s.mb = s.font_size * 1.33;
        }
        "h5" => {
            s.font_size = parent.font_size * 0.83;
            s.bold = true;
            s.mt = s.font_size * 1.67;
            s.mb = s.font_size * 1.67;
        }
        "h6" => {
            s.font_size = parent.font_size * 0.67;
            s.bold = true;
            s.mt = s.font_size * 2.33;
            s.mb = s.font_size * 2.33;
        }
        "p" => {
            s.mt = s.font_size;
            s.mb = s.font_size;
        }
        "ul" | "ol" => {
            s.mt = s.font_size;
            s.mb = s.font_size;
            s.pl = 28.0;
        }
        "a" => {
            s.color = 0x0000ee;
            s.underline = true;
        }
        "strong" | "b" => s.bold = true,
        "em" | "i" => s.italic = true,
        "u" | "ins" => s.underline = true,
        "small" => s.font_size = parent.font_size * 0.83,
        "big" => s.font_size = parent.font_size * 1.17,
        "hr" => {
            s.mt = 8.0;
            s.mb = 8.0;
            s.border_w = 1.0;
            s.border_color = 0x999999;
            s.border_top = true;
            s.border_right = false;
            s.border_bottom = false;
            s.border_left = false;
        }
        "blockquote" => {
            s.ml = 40.0;
            s.mr = 40.0;
            s.mt = 16.0;
            s.mb = 16.0;
        }
        "center" => s.align = 1,
        "pre" => {
            s.mt = 16.0;
            s.mb = 16.0;
        }
        _ => {}
    }
    s
}

// ---------------------------------------------------------------------------
// HTML parser
// ---------------------------------------------------------------------------

struct Node {
    tag: String,
    text: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
}

impl Node {
    fn new(tag: &str) -> Self {
        Node { tag: tag.to_string(), text: String::new(), attrs: Vec::new(), children: Vec::new() }
    }
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let end = tail.find(';').filter(|e| *e <= 10).and_then(|e| {
            let ent = &tail[1..e];
            let decoded: Option<char> = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "copy" => Some('©'),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "hellip" => Some('…'),
                "middot" => Some('·'),
                "times" => Some('×'),
                _ => {
                    if let Some(num) = ent.strip_prefix('#') {
                        if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                        } else {
                            num.parse::<u32>().ok().and_then(char::from_u32)
                        }
                    } else {
                        None
                    }
                }
            };
            decoded.map(|c| (c, e))
        });
        if let Some((c, e)) = end {
            out.push(c);
            rest = &tail[e + 1..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn is_void(tag: &str) -> bool {
    matches!(
        tag,
        "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta"
            | "param" | "source" | "track" | "wbr"
    )
}

fn is_raw_text(tag: &str) -> bool {
    matches!(tag, "style" | "script" | "title" | "textarea")
}

fn closes_p(tag: &str) -> bool {
    matches!(
        tag,
        "address" | "article" | "aside" | "blockquote" | "center" | "details" | "div" | "dl"
            | "fieldset" | "figcaption" | "figure" | "footer" | "form" | "h1" | "h2" | "h3"
            | "h4" | "h5" | "h6" | "header" | "hr" | "main" | "nav" | "ol" | "p" | "pre"
            | "section" | "table" | "ul"
    )
}

fn attach(stack: &mut Vec<Node>, node: Node) {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    }
}

fn parse_html(html: &str) -> Node {
    let mut stack: Vec<Node> = vec![Node::new("#document")];
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if bytes[i] == b'<' {
            if html[i..].starts_with("<!--") {
                if let Some(end) = html[i + 4..].find("-->") {
                    i += 4 + end + 3;
                } else {
                    break;
                }
                continue;
            }
            if html[i..].starts_with("<!") {
                if let Some(end) = html[i..].find('>') {
                    i += end + 1;
                } else {
                    break;
                }
                continue;
            }
            if html[i..].starts_with("</") {
                let Some(end) = html[i..].find('>') else { break };
                let name = html[i + 2..i + end].trim().to_ascii_lowercase();
                if let Some(pos) = stack.iter().rposition(|n| n.tag == name) {
                    while stack.len() > pos {
                        let n = stack.pop().unwrap();
                        attach(&mut stack, n);
                    }
                }
                i += end + 1;
                continue;
            }
            // Opening tag. Find the end of the tag, respecting quotes.
            let mut j = i + 1;
            let mut quote: Option<u8> = None;
            while j < len {
                let b = bytes[j];
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    break;
                }
                j += 1;
            }
            if j >= len {
                break;
            }
            let inner = &html[i + 1..j];
            i = j + 1;
            if inner.starts_with('/') || inner.is_empty() {
                continue;
            }
            let mut chars = inner.char_indices();
            let mut name_end = inner.len();
            for (idx, c) in chars.by_ref() {
                if c.is_whitespace() || c == '/' {
                    name_end = idx;
                    break;
                }
            }
            let name = inner[..name_end].to_ascii_lowercase();
            if name.is_empty() || !name.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false) {
                continue;
            }
            if name == "html" && stack.iter().any(|n| n.tag == "html") {
                continue;
            }
            let mut attrs = Vec::new();
            let mut a = &inner[name_end..];
            loop {
                a = a.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
                if a.is_empty() {
                    break;
                }
                let eq = a.find(|c: char| c.is_whitespace() || c == '=' || c == '/');
                let (aname, rest) = match eq {
                    Some(p) => (&a[..p], &a[p..]),
                    None => (a, ""),
                };
                let mut rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
                let mut value = String::new();
                if let Some(after_eq) = rest.strip_prefix('=') {
                    rest = after_eq.trim_start();
                    if let Some(q) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
                        if let Some(endq) = rest[1..].find(q) {
                            value = decode_entities(&rest[1..1 + endq]);
                            rest = &rest[2 + endq..];
                        } else {
                            value = decode_entities(&rest[1..]);
                            rest = "";
                        }
                    } else {
                        let endv = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
                        value = decode_entities(&rest[..endv]);
                        rest = &rest[endv..];
                    }
                }
                if !aname.is_empty() {
                    attrs.push((aname.to_ascii_lowercase(), value));
                }
                a = rest;
                if a.is_empty() {
                    break;
                }
                if !a.starts_with(|c: char| c.is_whitespace()) {
                    // Avoid a stuck loop on odd markup.
                    let step = a.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                    a = &a[step..];
                }
            }

            // Simple implicit closing rules.
            let top = stack.last().map(|n| n.tag.clone()).unwrap_or_default();
            if name == "body" && top == "head" {
                let n = stack.pop().unwrap();
                attach(&mut stack, n);
            }
            if name == "li" {
                while matches!(stack.last().map(|n| n.tag.as_str()), Some("li") | Some("p")) {
                    let n = stack.pop().unwrap();
                    attach(&mut stack, n);
                }
            }
            if closes_p(&name) {
                while stack.last().map(|n| n.tag.as_str()) == Some("p") {
                    let n = stack.pop().unwrap();
                    attach(&mut stack, n);
                }
            }
            if name != "li" && matches!(name.as_str(), "dt" | "dd" | "tr" | "td" | "th" | "option") {
                let closes: &[&str] = match name.as_str() {
                    "dt" | "dd" => &["dt", "dd"],
                    "tr" => &["tr", "td", "th"],
                    "td" | "th" => &["td", "th"],
                    _ => &["option"],
                };
                while stack.last().map(|n| closes.contains(&n.tag.as_str())).unwrap_or(false) {
                    let n = stack.pop().unwrap();
                    attach(&mut stack, n);
                }
            }

            let mut node = Node::new(&name);
            node.attrs = attrs;
            if is_void(&name) {
                attach(&mut stack, node);
                continue;
            }
            if is_raw_text(&name) {
                let lower = html[i..].to_ascii_lowercase();
                let close = format!("</{name}");
                let end = lower.find(&close).unwrap_or(html.len() - i) + i;
                if name == "style" || name == "title" || name == "textarea" {
                    node.text = html[i..end].to_string();
                }
                i = match html[end..].find('>') {
                    Some(e) => end + e + 1,
                    None => len,
                };
                attach(&mut stack, node);
                continue;
            }
            stack.push(node);
        } else {
            let end = html[i..].find('<').map(|e| i + e).unwrap_or(len);
            let raw = &html[i..end];
            if !raw.trim().is_empty() {
                let text = decode_entities(raw);
                let mut node = Node::new("#text");
                node.text = text;
                attach(&mut stack, node);
            }
            i = end;
        }
    }
    while stack.len() > 1 {
        let n = stack.pop().unwrap();
        attach(&mut stack, n);
    }
    stack.pop().unwrap()
}

fn collect_css(node: &Node, out: &mut String) {
    if node.tag == "style" {
        out.push_str(&node.text);
        out.push('\n');
    }
    for child in &node.children {
        collect_css(child, out);
    }
}

fn find_title(node: &Node) -> String {
    if node.tag == "title" {
        return node.text.trim().to_string();
    }
    for child in &node.children {
        let t = find_title(child);
        if !t.is_empty() {
            return t;
        }
    }
    String::new()
}

// ---------------------------------------------------------------------------
// CSS parser
// ---------------------------------------------------------------------------

struct Compound {
    tag: Option<String>,
    ids: Vec<String>,
    classes: Vec<String>,
}

struct Rule {
    chain: Vec<Compound>,
    spec: (u32, u32, u32),
    order: usize,
    decls: Vec<(String, String)>,
}

fn parse_compound(part: &str) -> Option<Compound> {
    if part.contains(':') || part.contains('[') || part.contains('>') || part.contains('+') || part.contains('~') {
        return None;
    }
    let mut c = Compound { tag: None, ids: Vec::new(), classes: Vec::new() };
    let mut cur = String::new();
    let mut mode = 't';
    for ch in part.chars() {
        if ch == '.' || ch == '#' {
            if !cur.is_empty() {
                match mode {
                    't' => c.tag = Some(cur.clone()),
                    '.' => c.classes.push(cur.clone()),
                    '#' => c.ids.push(cur.clone()),
                    _ => {}
                }
                cur.clear();
            }
            mode = ch;
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        match mode {
            't' => c.tag = Some(cur),
            '.' => c.classes.push(cur),
            '#' => c.ids.push(cur),
            _ => {}
        }
    }
    if c.tag.is_none() && c.ids.is_empty() && c.classes.is_empty() {
        return None;
    }
    Some(c)
}

fn parse_selector(sel: &str) -> Option<Vec<Compound>> {
    let mut chain = Vec::new();
    for part in sel.split_whitespace() {
        chain.push(parse_compound(part)?);
    }
    if chain.is_empty() {
        None
    } else {
        Some(chain)
    }
}

fn parse_css(css: &str) -> Vec<Rule> {
    let mut text = css.to_string();
    while let Some(a) = text.find("/*") {
        if let Some(b) = text[a + 2..].find("*/") {
            text.replace_range(a..a + 2 + b + 2, " ");
        } else {
            text.truncate(a);
            break;
        }
    }
    let mut rules = Vec::new();
    let mut order = 0usize;
    let mut rest = text.as_str();
    while let Some(open) = rest.find('{') {
        let Some(close_rel) = rest[open..].find('}') else { break };
        let sel_text = &rest[..open];
        let body = &rest[open + 1..open + close_rel];
        rest = &rest[open + close_rel + 1..];
        let decls = parse_decls(body);
        if decls.is_empty() {
            continue;
        }
        for sel in sel_text.split(',') {
            if let Some(chain) = parse_selector(sel) {
                let mut spec = (0u32, 0u32, 0u32);
                for c in &chain {
                    spec.0 += c.ids.len() as u32;
                    spec.1 += c.classes.len() as u32;
                    if c.tag.is_some() && c.tag.as_deref() != Some("*") {
                        spec.2 += 1;
                    }
                }
                rules.push(Rule { chain, spec, order, decls: decls.clone() });
                order += 1;
            }
        }
    }
    rules
}

struct AncInfo {
    tag: String,
    id: String,
    classes: Vec<String>,
}

fn compound_matches(c: &Compound, tag: &str, attrs: &[(String, String)]) -> bool {
    if let Some(t) = &c.tag {
        if t != "*" && t != tag {
            return false;
        }
    }
    let id = attrs.iter().find(|(k, _)| k == "id").map(|(_, v)| v.as_str()).unwrap_or("");
    if !c.ids.is_empty() && !c.ids.iter().all(|i| i == id) {
        return false;
    }
    if !c.classes.is_empty() {
        let classes: Vec<&str> = attrs
            .iter()
            .find(|(k, _)| k == "class")
            .map(|(_, v)| v.split_whitespace().collect())
            .unwrap_or_default();
        if !c.classes.iter().all(|cl| classes.contains(&cl.as_str())) {
            return false;
        }
    }
    true
}

fn selector_matches(chain: &[Compound], tag: &str, attrs: &[(String, String)], ancestors: &[AncInfo]) -> bool {
    if !compound_matches(chain.last().unwrap(), tag, attrs) {
        return false;
    }
    let mut want = chain.len() as isize - 2;
    for anc in ancestors.iter().rev() {
        if want < 0 {
            break;
        }
        if compound_matches(&chain[want as usize], &anc.tag, &[("id".to_string(), anc.id.clone()), ("class".to_string(), anc.classes.join(" "))]) {
            want -= 1;
        }
    }
    want < 0
}

// ---------------------------------------------------------------------------
// Styled tree: the parsed document with computed styles on every node
// ---------------------------------------------------------------------------

struct SNode {
    tag: String,
    text: String,
    attrs: Vec<(String, String)>,
    style: Style,
    children: Vec<SNode>,
}

fn style_tree(node: &Node, parent: &Style, rules: &[Rule], ancestors: &mut Vec<AncInfo>) -> SNode {
    let mut st = base_style(&node.tag, parent);
    let mut matched: Vec<&Rule> = rules
        .iter()
        .filter(|r| selector_matches(&r.chain, &node.tag, &node.attrs, ancestors))
        .collect();
    matched.sort_by(|a, b| (a.spec, a.order).cmp(&(b.spec, b.order)));
    for r in matched {
        for (prop, val) in &r.decls {
            apply_decl(&mut st, parent, prop, val);
        }
    }
    if let Some(inline) = node.attr("style") {
        for (prop, val) in parse_decls(inline) {
            apply_decl(&mut st, parent, &prop, &val);
        }
    }
    if node.tag == "#document" {
        st.display_none = false;
        st.is_block = true;
    }
    let mut children = Vec::new();
    if node.tag != "#text" {
        ancestors.push(AncInfo {
            tag: node.tag.clone(),
            id: node.attr("id").unwrap_or("").to_string(),
            classes: node
                .attr("class")
                .map(|c| c.split_whitespace().map(|s| s.to_string()).collect())
                .unwrap_or_default(),
        });
        for child in &node.children {
            children.push(style_tree(child, &st, rules, ancestors));
        }
        ancestors.pop();
    }
    SNode {
        tag: node.tag.clone(),
        text: node.text.clone(),
        attrs: node.attrs.clone(),
        style: st,
        children,
    }
}

impl SNode {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

// ---------------------------------------------------------------------------
// URL helpers
// ---------------------------------------------------------------------------

pub fn resolve_url(base: &str, href: &str) -> Option<String> {
    let h = href.trim();
    if h.is_empty() || h.starts_with('#') || h.starts_with("javascript:") || h.starts_with("mailto:") || h.starts_with("data:") {
        return None;
    }
    if h.starts_with("http://") || h.starts_with("https://") {
        return Some(h.to_string());
    }
    let (scheme, rest) = base.split_once("://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    if let Some(stripped) = h.strip_prefix("//") {
        return Some(format!("{scheme}://{stripped}"));
    }
    let scheme = scheme.to_ascii_lowercase();
    if h.starts_with('/') {
        return Some(format!("{scheme}://{host}{h}"));
    }
    if h.starts_with('?') {
        return Some(format!("{scheme}://{host}/{path}{h}"));
    }
    let dir = match path.rfind('/') {
        Some(p) => &path[..p],
        None => "",
    };
    if dir.is_empty() {
        Some(format!("{scheme}://{host}/{h}"))
    } else {
        Some(format!("{scheme}://{host}/{dir}/{h}"))
    }
}

// ---------------------------------------------------------------------------
// Text measuring and drawing (system font functions)
// ---------------------------------------------------------------------------

pub struct Painter {
    #[cfg(windows)]
    fonts: HashMap<(i32, bool, bool), HFONT>,
}

impl Painter {
    pub fn new() -> Self {
        Painter {
            #[cfg(windows)]
            fonts: HashMap::new(),
        }
    }

    #[cfg(windows)]
    fn font(&mut self, _hdc: HDC, px: i32, bold: bool, italic: bool) -> HFONT {
        if let Some(f) = self.fonts.get(&(px, bold, italic)) {
            return *f;
        }
        let name: Vec<u16> = "Segoe UI".encode_utf16().chain(std::iter::once(0)).collect();
        let f = unsafe {
            CreateFontW(
                -px,
                0,
                0,
                0,
                if bold { 700 } else { 400 },
                if italic { 1u32 } else { 0 },
                0u32,
                0u32,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                (DEFAULT_PITCH | FF_DONTCARE) as u32,
                name.as_ptr(),
            )
        };
        self.fonts.insert((px, bold, italic), f);
        f
    }

    #[cfg(windows)]
    pub fn measure(&mut self, hdc: HDC, text: &str, size: f64, bold: bool, italic: bool, scale: f64) -> f64 {
        if text.trim().is_empty() {
            return 0.0;
        }
        let px = (size * scale).round().max(1.0) as i32;
        let font = self.font(hdc, px, bold, italic);
        unsafe {
            SelectObject(hdc, font as HGDIOBJ);
            let wide: Vec<u16> = text.encode_utf16().collect();
            let mut sz = SIZE { cx: 0, cy: 0 };
            GetTextExtentPoint32W(hdc, wide.as_ptr(), wide.len() as i32, &mut sz);
            (sz.cx as f64) / scale + 0.4
        }
    }

    #[cfg(not(windows))]
    pub fn measure(&mut self, _hdc: usize, text: &str, size: f64, _bold: bool, _italic: bool, _scale: f64) -> f64 {
        text.chars().count() as f64 * size * 0.55
    }

    #[cfg(windows)]
    pub fn paint(&mut self, hdc: HDC, layout: &Layout, scroll: f64, scale: f64, width: i32, height: i32) {
        self.fill(hdc, 0, 0, width, height, layout.bg);
        unsafe {
            SetBkMode(hdc, TRANSPARENT as i32);
        }
        for cmd in &layout.cmds {
            match cmd {
                Draw::Rect { x, y, w, h, color } => {
                    let sx = (*x * scale).round() as i32;
                    let sy = ((*y - scroll) * scale).round() as i32;
                    let sw = (*w * scale).round().max(1.0) as i32;
                    let sh = (*h * scale).round().max(1.0) as i32;
                    if sy > height || sy + sh < 0 || sx > width || sx + sw < 0 {
                        continue;
                    }
                    self.fill(hdc, sx, sy, sw, sh, *color);
                }
                Draw::Text { x, y, text, size, bold, italic, color } => {
                    let sx = (*x * scale).round() as i32;
                    let sy = ((*y - scroll) * scale).round() as i32;
                    let px = (*size * scale).round().max(1.0) as i32;
                    if sy > height + px || sy + px * 2 < 0 || text.is_empty() {
                        continue;
                    }
                    let font = self.font(hdc, px, *bold, *italic);
                    let wide: Vec<u16> = text.encode_utf16().collect();
                    unsafe {
                        SelectObject(hdc, font as HGDIOBJ);
                        SetTextColor(hdc, colorref(*color));
                        let top = sy + (px as f64 * 0.10) as i32;
                        TextOutW(hdc, sx, top, wide.as_ptr(), wide.len() as i32);
                    }
                }
            }
        }
    }

    #[cfg(not(windows))]
    pub fn paint(&mut self, _hdc: usize, _layout: &Layout, _scroll: f64, _scale: f64, _width: i32, _height: i32) {}

    #[cfg(windows)]
    fn fill(&self, hdc: HDC, x: i32, y: i32, w: i32, h: i32, color: u32) {
        unsafe {
            let brush: HBRUSH = CreateSolidBrush(colorref(color));
            let rect = windows_sys::Win32::Foundation::RECT { left: x, top: y, right: x + w, bottom: y + h };
            FillRect(hdc, &rect, brush);
            DeleteObject(brush as HGDIOBJ);
        }
    }
}

#[cfg(windows)]
fn colorref(rgb: u32) -> u32 {
    let r = (rgb >> 16) & 0xff;
    let g = (rgb >> 8) & 0xff;
    let b = rgb & 0xff;
    r | (g << 8) | (b << 16)
}

impl Drop for Painter {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            for (_, f) in self.fonts.drain() {
                unsafe {
                    DeleteObject(f as HGDIOBJ);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

struct Token {
    text: String,
    style: Style,
    link: Option<String>,
    kind: u8, // 0 word, 1 space, 2 line break
}

struct Piece {
    text: String,
    style: Style,
    link: Option<String>,
    width: f64,
}

struct Layouter<'a> {
    painter: &'a mut Painter,
    #[cfg(windows)]
    hdc: HDC,
    #[cfg(not(windows))]
    hdc: usize,
    scale: f64,
    base_url: String,
    cmds: Vec<Draw>,
    links: Vec<LinkBox>,
}

const LINE_HEIGHT: f64 = 1.42;

impl Layouter<'_> {
    fn measure(&mut self, text: &str, style: &Style) -> f64 {
        self.painter.measure(self.hdc, text, style.font_size, style.bold, style.italic, self.scale)
    }

    fn tokenize_text(&mut self, text: &str, style: &Style, link: Option<String>, tokens: &mut Vec<Token>) {
        let mut word = String::new();
        let mut had_space = false;
        for ch in text.chars() {
            if ch.is_whitespace() {
                if !word.is_empty() {
                    tokens.push(Token { text: std::mem::take(&mut word), style: *style, link: link.clone(), kind: 0 });
                }
                had_space = true;
            } else {
                if had_space {
                    tokens.push(Token { text: " ".to_string(), style: *style, link: None, kind: 1 });
                    had_space = false;
                }
                word.push(ch);
            }
        }
        if !word.is_empty() {
            tokens.push(Token { text: word, style: *style, link, kind: 0 });
        }
        if had_space {
            tokens.push(Token { text: " ".to_string(), style: *style, link: None, kind: 1 });
        }
    }

    fn collect_inline(&mut self, node: &SNode, link: Option<String>, tokens: &mut Vec<Token>) {
        if node.style.display_none {
            return;
        }
        if node.tag == "#text" {
            self.tokenize_text(&node.text, &node.style, link, tokens);
            return;
        }
        if node.tag == "br" {
            tokens.push(Token { text: String::new(), style: node.style, link: None, kind: 2 });
            return;
        }
        if node.tag == "img" {
            let alt = node.attr("alt").unwrap_or("");
            let text = if alt.is_empty() { "[image]".to_string() } else { format!("[image: {alt}]") };
            tokens.push(Token { text, style: node.style, link: None, kind: 0 });
            return;
        }
        let mut next_link = link;
        if node.tag == "a" {
            if let Some(href) = node.attr("href") {
                if let Some(resolved) = resolve_url(&self.base_url, href) {
                    next_link = Some(resolved);
                }
            }
        }
        for child in &node.children {
            self.collect_inline(child, next_link.clone(), tokens);
        }
    }

    fn flush_inline(&mut self, tokens: &mut Vec<Token>, x: f64, mut y: f64, width: f64) -> f64 {
        if tokens.is_empty() {
            return y;
        }
        let mut lines: Vec<Vec<Piece>> = vec![Vec::new()];
        let mut line_w = 0.0f64;
        let mut pending_space = false;

        for tok in tokens.drain(..) {
            match tok.kind {
                2 => {
                    lines.push(Vec::new());
                    line_w = 0.0;
                    pending_space = false;
                }
                1 => {
                    if !lines.last().map(|l| l.is_empty()).unwrap_or(true) {
                        pending_space = true;
                    }
                }
                _ => {
                    let mut text = tok.text;
                    if pending_space {
                        text.insert(0, ' ');
                        pending_space = false;
                    }
                    let mut w = self.measure(&text, &tok.style);
                    let line_empty = lines.last().map(|l| l.is_empty()).unwrap_or(true);
                    if line_w + w > width && !line_empty {
                        lines.push(Vec::new());
                        line_w = 0.0;
                        if text.starts_with(' ') {
                            text.remove(0);
                        }
                        w = self.measure(&text, &tok.style);
                    }
                    line_w += w;
                    lines.last_mut().unwrap().push(Piece { text, style: tok.style, link: tok.link, width: w });
                }
            }
        }

        for line in &lines {
            if line.is_empty() {
                y += 16.0 * LINE_HEIGHT;
                continue;
            }
            let mut line_h = 0.0f64;
            let mut total_w = 0.0f64;
            for p in line {
                line_h = line_h.max(p.style.font_size * LINE_HEIGHT);
                total_w += p.width;
            }
            let align = line.first().map(|p| p.style.align).unwrap_or(0);
            let offset = match align {
                1 => ((width - total_w) / 2.0).max(0.0),
                2 => (width - total_w).max(0.0),
                _ => 0.0,
            };
            let mut px = x + offset;
            for p in line {
                let size = p.style.font_size;
                if !p.text.trim().is_empty() {
                    self.cmds.push(Draw::Text {
                        x: px,
                        y,
                        text: p.text.clone(),
                        size,
                        bold: p.style.bold,
                        italic: p.style.italic,
                        color: p.style.color,
                    });
                    if p.style.underline {
                        self.cmds.push(Draw::Rect {
                            x: px,
                            y: y + size * 1.16,
                            w: p.width,
                            h: (size * 0.07).max(1.0),
                            color: p.style.color,
                        });
                    }
                }
                if let Some(href) = &p.link {
                    if p.width > 0.5 {
                        let trimmed = p.text.trim_start();
                        let lead = self.measure(&p.text[..p.text.len() - trimmed.len()], &p.style);
                        self.links.push(LinkBox {
                            x: px + lead,
                            y,
                            w: (p.width - lead).max(0.0),
                            h: line_h,
                            href: href.clone(),
                        });
                    }
                }
                px += p.width;
            }
            y += line_h;
        }
        y
    }

    fn layout_block(&mut self, node: &SNode, x: f64, y: f64, width: f64, marker: u32) -> f64 {
        let s = node.style;
        if s.display_none || node.tag == "#text" {
            return 0.0;
        }
        let bw = s.border_w;
        let bt = if s.border_top { bw } else { 0.0 };
        let br = if s.border_right { bw } else { 0.0 };
        let bb = if s.border_bottom { bw } else { 0.0 };
        let bl = if s.border_left { bw } else { 0.0 };
        let available = (width - s.ml - s.mr).max(0.0);
        let box_w = if s.max_width > 0.0 { available.min(s.max_width) } else { available };
        let auto_left = if s.ml_auto && s.mr_auto {
            ((available - box_w) / 2.0).max(0.0)
        } else if s.ml_auto {
            (available - box_w).max(0.0)
        } else {
            0.0
        };
        let box_x = x + s.ml + auto_left;
        let box_y = y + s.mt;
        let content_x = box_x + bl + s.pl;
        let content_w = (box_w - bl - br - s.pl - s.pr).max(0.0);

        let insert_at = self.cmds.len();
        let mut cy = box_y + bt + s.pt;
        let mut tokens: Vec<Token> = Vec::new();
        if node.tag == "li" {
            if marker == 1 {
                tokens.push(Token { text: "•".to_string(), style: s, link: None, kind: 0 });
                tokens.push(Token { text: " ".to_string(), style: s, link: None, kind: 1 });
            } else if marker >= 2 {
                tokens.push(Token { text: format!("{}.", marker - 1), style: s, link: None, kind: 0 });
                tokens.push(Token { text: " ".to_string(), style: s, link: None, kind: 1 });
            }
        }

        let mut item_count = 0u32;
        for child in &node.children {
            let cs = &child.style;
            if cs.display_none {
                continue;
            }
            if child.tag == "#text" {
                self.tokenize_text(&child.text, cs, None, &mut tokens);
            } else if cs.is_block || child.tag == "li" {
                cy = self.flush_inline(&mut tokens, content_x, cy, content_w);
                let child_marker = if child.tag == "li" {
                    if node.tag == "ul" {
                        1
                    } else if node.tag == "ol" {
                        item_count += 1;
                        2 + item_count
                    } else {
                        0
                    }
                } else {
                    0
                };
                cy += self.layout_block(child, content_x, cy, content_w, child_marker);
            } else {
                self.collect_inline(child, None, &mut tokens);
            }
        }
        cy = self.flush_inline(&mut tokens, content_x, cy, content_w);

        let content_top = box_y + bt + s.pt;
        let content_h = (cy - content_top).max(0.0);
        let box_h = content_h + s.pt + s.pb + bt + bb;

        let mut under: Vec<Draw> = Vec::new();
        if box_w > 0.0 && box_h > 0.0 {
            if let Some(bg) = s.bg {
                under.push(Draw::Rect { x: box_x, y: box_y, w: box_w, h: box_h, color: bg });
            }
            if bw > 0.0 {
                if s.border_top {
                    under.push(Draw::Rect { x: box_x, y: box_y, w: box_w, h: bw, color: s.border_color });
                }
                if s.border_bottom {
                    under.push(Draw::Rect { x: box_x, y: box_y + box_h - bw, w: box_w, h: bw, color: s.border_color });
                }
                if s.border_left {
                    under.push(Draw::Rect { x: box_x, y: box_y + bt, w: bw, h: (box_h - bt - bb).max(0.0), color: s.border_color });
                }
                if s.border_right {
                    under.push(Draw::Rect { x: box_x + box_w - bw, y: box_y + bt, w: bw, h: (box_h - bt - bb).max(0.0), color: s.border_color });
                }
            }
        }
        if !under.is_empty() {
            self.cmds.splice(insert_at..insert_at, under);
        }
        s.mt + box_h + s.mb
    }
}

fn find_body_bg(node: &SNode) -> Option<u32> {
    if node.tag == "body" {
        return node.style.bg;
    }
    for child in &node.children {
        if let Some(bg) = find_body_bg(child) {
            return Some(bg);
        }
    }
    None
}

pub fn layout_document(
    html: &str,
    width: f64,
    base_url: &str,
    painter: &mut Painter,
    hdc: HDC,
    scale: f64,
) -> Layout {
    let doc = parse_html(html);
    let mut css = String::new();
    collect_css(&doc, &mut css);
    let rules = parse_css(&css);
    let root_style = Style::default();
    let mut ancestors = Vec::new();
    let styled = style_tree(&doc, &root_style, &rules, &mut ancestors);
    let title = find_title(&doc);
    let bg = find_body_bg(&styled).unwrap_or(0xffffff);
    let mut lay = Layouter {
        painter,
        hdc,
        scale,
        base_url: base_url.to_string(),
        cmds: Vec::new(),
        links: Vec::new(),
    };
    let height = lay.layout_block(&styled, 0.0, 0.0, width, 0);
    Layout { cmds: lay.cmds, links: lay.links, height: height.max(0.0), bg, title }
}

// ---------------------------------------------------------------------------
// Simple built-in pages
// ---------------------------------------------------------------------------

pub const DEMO_HTML: &str = include_str!("../assets/engine/demo.html");

pub const LOADING_HTML: &str = "<!doctype html><html><head><title>Loading</title></head><body style=\"background:#f4f1ea;margin:0\"><div style=\"background:#f4f1ea;padding:40px;text-align:center\"><h2>Loading...</h2><p style=\"color:#6b6b70\">Swivly engine is getting the page.</p></div></body></html>";

pub fn error_html(message: &str) -> String {
    let safe = message
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("<!doctype html><html><head><title>Could not load the page</title></head><body><div style=\"padding:24px\"><h2 style=\"color:#b3261e\">Could not load the page</h2><p style=\"color:#444\">{safe}</p><p style=\"color:#6b6b70\">This is the Swivly engine preview. It only renders simple HTML and CSS.</p></div></body></html>")
}
