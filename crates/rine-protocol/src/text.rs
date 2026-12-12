//! Text components. On the network (play/config) components are NBT; in the
//! status response and login disconnect they are JSON.
//!
//! The model mirrors vanilla `Component`: one content (literal text,
//! translatable key with arguments, keybind, or any other content passed
//! through as raw NBT fields), a style, and `extra` siblings.

use crate::buf::Writer;
use crate::nbt::{self, Tag};
use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PrimitiveArg {
    Bool(bool),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
}

impl PrimitiveArg {
    #[inline]
    fn tag_id(self) -> u8 {
        match self {
            Self::Bool(_) => nbt::BYTE,
            Self::Int(_) => nbt::INT,
            Self::Long(_) => nbt::LONG,
            Self::Float(_) => nbt::FLOAT,
            Self::Double(_) => nbt::DOUBLE,
        }
    }

    #[inline]
    fn to_nbt(self) -> Tag {
        match self {
            Self::Bool(v) => Tag::Byte(i8::from(v)),
            Self::Int(v) => Tag::Int(v),
            Self::Long(v) => Tag::Long(v),
            Self::Float(v) => Tag::Float(v),
            Self::Double(v) => Tag::Double(v),
        }
    }

    #[inline]
    fn write_payload<W: Writer + ?Sized>(self, w: &mut W) {
        match self {
            Self::Bool(v) => w.w_i8(i8::from(v)),
            Self::Int(v) => w.w_i32(v),
            Self::Long(v) => w.w_i64(v),
            Self::Float(v) => w.w_f32(v),
            Self::Double(v) => w.w_f64(v),
        }
    }

    pub fn write_plain(self, out: &mut String) {
        use std::fmt::Write;
        match self {
            Self::Bool(v) => out.push_str(if v { "true" } else { "false" }),
            Self::Int(v) => {
                let _ = write!(out, "{v}");
            }
            Self::Long(v) => {
                let _ = write!(out, "{v}");
            }
            Self::Float(v) => {
                let _ = write!(out, "{v}");
            }
            Self::Double(v) => {
                let _ = write!(out, "{v}");
            }
        }
    }

    fn to_plain_string(self) -> String {
        let mut s = String::new();
        self.write_plain(&mut s);
        s
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    Text,
    Translate { key: Cow<'static, str>, fallback: Option<String>, with: Vec<Text> },
    Keybind(String),
    /// Primitive argument for `TranslatableContents.with` (`Number | Boolean` in Vanilla 26.3).
    Primitive(PrimitiveArg),
    /// Content fields copied verbatim (object/sprite, unresolved nbt...).
    Raw(Vec<(String, Tag)>),
}

impl Default for Content {
    fn default() -> Self {
        Content::Text
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Text {
    pub text: String,
    pub content: Content,
    pub color: Option<Cow<'static, str>>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underlined: Option<bool>,
    pub strikethrough: Option<bool>,
    pub obfuscated: Option<bool>,
    pub font: Option<String>,
    pub insertion: Option<String>,
    pub shadow_color: Option<i32>,
    /// `click_event` compound (see `click_*` helpers).
    pub click: Option<Box<Tag>>,
    /// `hover_event` compound (see `hover_*` helpers).
    pub hover: Option<Box<Tag>>,
    pub extra: Vec<Text>,
}

impl Text {
    pub fn plain(s: impl Into<String>) -> Self {
        Self { text: s.into(), ..Default::default() }
    }
    pub fn primitive(p: PrimitiveArg) -> Self {
        Self { content: Content::Primitive(p), ..Default::default() }
    }
    pub fn empty() -> Self {
        Self::default()
    }
    /// Translatable component; arguments are components.
    pub fn tr(key: impl Into<Cow<'static, str>>, with: Vec<Text>) -> Self {
        Self { content: Content::Translate { key: key.into(), fallback: None, with }, ..Default::default() }
    }
    /// Translatable component without arguments.
    pub fn key(key: impl Into<Cow<'static, str>>) -> Self {
        Self::tr(key, Vec::new())
    }
    pub fn color(mut self, c: impl Into<Cow<'static, str>>) -> Self {
        self.color = Some(c.into());
        self
    }
    pub fn bold(mut self) -> Self {
        self.bold = Some(true);
        self
    }
    pub fn italic(mut self) -> Self {
        self.italic = Some(true);
        self
    }
    pub fn underlined(mut self) -> Self {
        self.underlined = Some(true);
        self
    }
    pub fn insertion(mut self, s: impl Into<String>) -> Self {
        self.insertion = Some(s.into());
        self
    }
    pub fn push(mut self, t: Text) -> Self {
        self.extra.push(t);
        self
    }
    pub fn on_click(mut self, c: Tag) -> Self {
        self.click = Some(Box::new(c));
        self
    }
    pub fn on_hover(mut self, h: Tag) -> Self {
        self.hover = Some(Box::new(h));
        self
    }
    /// Only fills style fields that are unset (vanilla `Style.applyTo`
    /// order: `self` wins).
    pub fn with_style_from(mut self, s: &Text) -> Self {
        if self.color.is_none() {
            self.color = s.color.clone();
        }
        macro_rules! inherit {
            ($($f:ident),*) => {$( if self.$f.is_none() { self.$f = s.$f.clone(); } )*};
        }
        inherit!(bold, italic, underlined, strikethrough, obfuscated, font, insertion, shadow_color, click, hover);
        self
    }

    /// Plain string of the whole component (literals only, translation keys
    /// are kept as keys). Used for logs and `getString()`-like checks.
    pub fn plain_string(&self) -> String {
        let mut s = String::new();
        self.collect_plain(&mut s);
        s
    }
    fn collect_plain(&self, s: &mut String) {
        match &self.content {
            Content::Text => s.push_str(&self.text),
            Content::Translate { key, with, .. } => {
                s.push_str(key);
                if !with.is_empty() {
                    s.push('[');
                    for (i, w) in with.iter().enumerate() {
                        if i > 0 {
                            s.push_str(", ");
                        }
                        w.collect_plain(s);
                    }
                    s.push(']');
                }
            }
            Content::Keybind(k) => s.push_str(k),
            Content::Primitive(p) => p.write_plain(s),
            Content::Raw(_) => {}
        }
        for e in &self.extra {
            e.collect_plain(s);
        }
    }

    fn has_style(&self) -> bool {
        self.color.is_some()
            || self.bold.is_some()
            || self.italic.is_some()
            || self.underlined.is_some()
            || self.strikethrough.is_some()
            || self.obfuscated.is_some()
            || self.font.is_some()
            || self.insertion.is_some()
            || self.shadow_color.is_some()
            || self.click.is_some()
            || self.hover.is_some()
    }

    #[inline]
    fn is_plain_string(&self) -> bool {
        matches!(self.content, Content::Text) && !self.has_style() && self.extra.is_empty()
    }

    #[inline]
    fn bare_primitive(&self) -> Option<PrimitiveArg> {
        if !self.has_style() && self.extra.is_empty() {
            if let Content::Primitive(p) = self.content {
                return Some(p);
            }
        }
        None
    }

    #[inline]
    fn is_raw_empty_key_wrapper(&self) -> bool {
        matches!(&self.content, Content::Raw(fields) if fields.len() == 1 && fields[0].0.is_empty())
            && !self.has_style()
            && self.extra.is_empty()
    }

    /// Streams network-format NBT directly into `w` without building an intermediate `Tag` tree.
    pub fn write_network_nbt<W: Writer + ?Sized>(&self, w: &mut W) {
        if self.is_plain_string() {
            w.w_u8(nbt::STRING);
            nbt::write_mutf8(w, &self.text);
        } else if let Some(p) = self.bare_primitive() {
            w.w_u8(nbt::STRING);
            nbt::write_mutf8(w, &p.to_plain_string());
        } else {
            w.w_u8(nbt::COMPOUND);
            self.write_compound_payload(w);
        }
    }

    fn write_compound_payload<W: Writer + ?Sized>(&self, w: &mut W) {
        match &self.content {
            Content::Text => {
                w.w_u8(nbt::STRING);
                nbt::write_mutf8(w, "text");
                nbt::write_mutf8(w, &self.text);
            }
            Content::Translate { key, fallback, with } => {
                w.w_u8(nbt::STRING);
                nbt::write_mutf8(w, "translate");
                nbt::write_mutf8(w, key);
                if let Some(f) = fallback {
                    w.w_u8(nbt::STRING);
                    nbt::write_mutf8(w, "fallback");
                    nbt::write_mutf8(w, f);
                }
                if !with.is_empty() {
                    w.w_u8(nbt::LIST);
                    nbt::write_mutf8(w, "with");
                    write_with_list_payload(w, with);
                }
            }
            Content::Keybind(k) => {
                w.w_u8(nbt::STRING);
                nbt::write_mutf8(w, "keybind");
                nbt::write_mutf8(w, k);
            }
            Content::Primitive(p) => {
                w.w_u8(nbt::STRING);
                nbt::write_mutf8(w, "text");
                nbt::write_mutf8(w, &p.to_plain_string());
            }
            Content::Raw(fields) => {
                for (k, v) in fields {
                    w.w_u8(v.id());
                    nbt::write_mutf8(w, k);
                    v.write_payload(w);
                }
            }
        }
        if let Some(col) = &self.color {
            w.w_u8(nbt::STRING);
            nbt::write_mutf8(w, "color");
            nbt::write_mutf8(w, col);
        }
        let flags = [
            ("bold", self.bold),
            ("italic", self.italic),
            ("underlined", self.underlined),
            ("strikethrough", self.strikethrough),
            ("obfuscated", self.obfuscated),
        ];
        for (k, v) in flags {
            if let Some(v) = v {
                w.w_u8(nbt::BYTE);
                nbt::write_mutf8(w, k);
                w.w_i8(v as i8);
            }
        }
        if let Some(f) = &self.font {
            w.w_u8(nbt::STRING);
            nbt::write_mutf8(w, "font");
            nbt::write_mutf8(w, f);
        }
        if let Some(i) = &self.insertion {
            w.w_u8(nbt::STRING);
            nbt::write_mutf8(w, "insertion");
            nbt::write_mutf8(w, i);
        }
        if let Some(s) = self.shadow_color {
            w.w_u8(nbt::INT);
            nbt::write_mutf8(w, "shadow_color");
            w.w_i32(s);
        }
        if let Some(cl) = &self.click {
            w.w_u8(cl.id());
            nbt::write_mutf8(w, "click_event");
            cl.write_payload(w);
        }
        if let Some(h) = &self.hover {
            w.w_u8(h.id());
            nbt::write_mutf8(w, "hover_event");
            h.write_payload(w);
        }
        if !self.extra.is_empty() {
            w.w_u8(nbt::LIST);
            nbt::write_mutf8(w, "extra");
            write_component_list_payload(w, &self.extra);
        }
        w.w_u8(nbt::END);
    }

    pub fn to_nbt(&self) -> Tag {
        if matches!(self.content, Content::Text) && !self.has_style() && self.extra.is_empty() {
            return Tag::String(self.text.clone());
        }
        if let Some(p) = self.bare_primitive() {
            return Tag::String(p.to_plain_string());
        }
        let mut c: Vec<(String, Tag)> = Vec::new();
        match &self.content {
            Content::Text => c.push(("text".into(), Tag::String(self.text.clone()))),
            Content::Translate { key, fallback, with } => {
                c.push(("translate".into(), Tag::String(key.to_string())));
                if let Some(f) = fallback {
                    c.push(("fallback".into(), Tag::String(f.clone())));
                }
                if !with.is_empty() {
                    c.push(("with".into(), with_component_list(with)));
                }
            }
            Content::Keybind(k) => c.push(("keybind".into(), Tag::String(k.clone()))),
            Content::Primitive(p) => c.push(("text".into(), Tag::String(p.to_plain_string()))),
            Content::Raw(fields) => c.extend(fields.iter().cloned()),
        }
        if let Some(col) = &self.color {
            c.push(("color".into(), Tag::String(col.to_string())));
        }
        let flags = [
            ("bold", self.bold),
            ("italic", self.italic),
            ("underlined", self.underlined),
            ("strikethrough", self.strikethrough),
            ("obfuscated", self.obfuscated),
        ];
        for (k, v) in flags {
            if let Some(v) = v {
                c.push((k.into(), Tag::Byte(v as i8)));
            }
        }
        if let Some(f) = &self.font {
            c.push(("font".into(), Tag::String(f.clone())));
        }
        if let Some(i) = &self.insertion {
            c.push(("insertion".into(), Tag::String(i.clone())));
        }
        if let Some(s) = self.shadow_color {
            c.push(("shadow_color".into(), Tag::Int(s)));
        }
        if let Some(cl) = &self.click {
            c.push(("click_event".into(), (**cl).clone()));
        }
        if let Some(h) = &self.hover {
            c.push(("hover_event".into(), (**h).clone()));
        }
        if !self.extra.is_empty() {
            c.push(("extra".into(), component_list(&self.extra)));
        }
        Tag::Compound(c)
    }

    pub fn to_json(&self) -> String {
        let mut s = String::from("{");
        let mut first = true;
        let push_key = |s: &mut String, first: &mut bool, key: &str| {
            if !*first {
                s.push(',');
            }
            *first = false;
            s.push_str(&json_str(key));
            s.push(':');
        };
        match &self.content {
            Content::Text => {
                push_key(&mut s, &mut first, "text");
                s.push_str(&json_str(&self.text));
            }
            Content::Translate { key, fallback, with } => {
                push_key(&mut s, &mut first, "translate");
                s.push_str(&json_str(key));
                if let Some(fb) = fallback {
                    push_key(&mut s, &mut first, "fallback");
                    s.push_str(&json_str(fb));
                }
                if !with.is_empty() {
                    push_key(&mut s, &mut first, "with");
                    s.push('[');
                    for (i, w) in with.iter().enumerate() {
                        if i > 0 {
                            s.push(',');
                        }
                        if let Some(p) = w.bare_primitive() {
                            write_tag_json(&mut s, &p.to_nbt());
                        } else {
                            s.push_str(&w.to_json());
                        }
                    }
                    s.push(']');
                }
            }
            Content::Keybind(k) => {
                push_key(&mut s, &mut first, "keybind");
                s.push_str(&json_str(k));
            }
            Content::Primitive(p) => {
                push_key(&mut s, &mut first, "text");
                s.push_str(&json_str(&p.to_plain_string()));
            }
            Content::Raw(fields) => {
                for (k, v) in fields {
                    push_key(&mut s, &mut first, k);
                    write_tag_json(&mut s, v);
                }
            }
        }
        if let Some(c) = &self.color {
            push_key(&mut s, &mut first, "color");
            s.push_str(&json_str(c));
        }
        let flags = [
            ("bold", self.bold),
            ("italic", self.italic),
            ("underlined", self.underlined),
            ("strikethrough", self.strikethrough),
            ("obfuscated", self.obfuscated),
        ];
        for (name, val) in flags {
            if let Some(b) = val {
                push_key(&mut s, &mut first, name);
                s.push_str(if b { "true" } else { "false" });
            }
        }
        if let Some(f) = &self.font {
            push_key(&mut s, &mut first, "font");
            s.push_str(&json_str(f));
        }
        if let Some(i) = &self.insertion {
            push_key(&mut s, &mut first, "insertion");
            s.push_str(&json_str(i));
        }
        if let Some(sc) = self.shadow_color {
            push_key(&mut s, &mut first, "shadow_color");
            let _ = std::fmt::Write::write_fmt(&mut s, format_args!("{sc}"));
        }
        if let Some(cl) = &self.click {
            push_key(&mut s, &mut first, "click_event");
            write_tag_json(&mut s, cl);
        }
        if let Some(h) = &self.hover {
            push_key(&mut s, &mut first, "hover_event");
            write_tag_json(&mut s, h);
        }
        if !self.extra.is_empty() {
            push_key(&mut s, &mut first, "extra");
            s.push('[');
            for (i, e) in self.extra.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                s.push_str(&e.to_json());
            }
            s.push(']');
        }
        s.push('}');
        s
    }
}

impl From<&str> for Text {
    fn from(s: &str) -> Self {
        Text::plain(s)
    }
}
impl From<String> for Text {
    fn from(s: String) -> Self {
        Text::plain(s)
    }
}

/// Converts a value into a `TranslatableContents.with` argument, preserving
/// numbers and booleans as raw NBT primitives (matching Vanilla 26.3
/// `TranslatableContents.PRIMITIVE_ARG_CODEC`).
pub trait IntoTextArg {
    fn into_text_arg(self) -> Text;
}

impl IntoTextArg for Text {
    #[inline]
    fn into_text_arg(self) -> Text {
        self
    }
}
impl IntoTextArg for &str {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::plain(self)
    }
}
impl IntoTextArg for String {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::plain(self)
    }
}
impl IntoTextArg for &String {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::plain(self.as_str())
    }
}
impl IntoTextArg for Cow<'_, str> {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::plain(self.into_owned())
    }
}
impl IntoTextArg for &Cow<'_, str> {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::plain(self.as_ref())
    }
}
impl IntoTextArg for char {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::plain(self.to_string())
    }
}
impl IntoTextArg for bool {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::primitive(PrimitiveArg::Bool(self))
    }
}
impl IntoTextArg for i8 {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::primitive(PrimitiveArg::Int(self as i32))
    }
}
impl IntoTextArg for i16 {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::primitive(PrimitiveArg::Int(self as i32))
    }
}
impl IntoTextArg for i32 {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::primitive(PrimitiveArg::Int(self))
    }
}
impl IntoTextArg for i64 {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::primitive(PrimitiveArg::Long(self))
    }
}
impl IntoTextArg for isize {
    #[inline]
    fn into_text_arg(self) -> Text {
        match i32::try_from(self) {
            Ok(v) => Text::primitive(PrimitiveArg::Int(v)),
            Err(_) => Text::primitive(PrimitiveArg::Long(self as i64)),
        }
    }
}
impl IntoTextArg for u8 {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::primitive(PrimitiveArg::Int(self as i32))
    }
}
impl IntoTextArg for u16 {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::primitive(PrimitiveArg::Int(self as i32))
    }
}
impl IntoTextArg for u32 {
    #[inline]
    fn into_text_arg(self) -> Text {
        match i32::try_from(self) {
            Ok(v) => Text::primitive(PrimitiveArg::Int(v)),
            Err(_) => Text::primitive(PrimitiveArg::Long(self as i64)),
        }
    }
}
impl IntoTextArg for u64 {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::primitive(PrimitiveArg::Long(self as i64))
    }
}
impl IntoTextArg for usize {
    #[inline]
    fn into_text_arg(self) -> Text {
        match i32::try_from(self) {
            Ok(v) => Text::primitive(PrimitiveArg::Int(v)),
            Err(_) => Text::primitive(PrimitiveArg::Long(self as i64)),
        }
    }
}
impl IntoTextArg for f32 {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::primitive(PrimitiveArg::Float(self))
    }
}
impl IntoTextArg for f64 {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::primitive(PrimitiveArg::Double(self))
    }
}
impl IntoTextArg for std::fmt::Arguments<'_> {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::plain(self.to_string())
    }
}
macro_rules! impl_copy_ref {
    ($($t:ty),*) => {$(
        impl IntoTextArg for &$t {
            #[inline]
            fn into_text_arg(self) -> Text {
                (*self).into_text_arg()
            }
        }
    )*};
}
impl IntoTextArg for uuid::Uuid {
    #[inline]
    fn into_text_arg(self) -> Text {
        Text::plain(self.to_string())
    }
}
impl_copy_ref!(&str, char, bool, i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f32, f64, uuid::Uuid);

/// `click_event` builders (26.3 NBT shape).
pub fn click_suggest(cmd: impl Into<String>) -> Tag {
    Tag::compound().with("action", Tag::String("suggest_command".into())).with("command", Tag::String(cmd.into()))
}
pub fn click_run(cmd: impl Into<String>) -> Tag {
    Tag::compound().with("action", Tag::String("run_command".into())).with("command", Tag::String(cmd.into()))
}
pub fn click_copy(v: impl Into<String>) -> Tag {
    Tag::compound().with("action", Tag::String("copy_to_clipboard".into())).with("value", Tag::String(v.into()))
}
pub fn click_url(u: impl Into<String>) -> Tag {
    Tag::compound().with("action", Tag::String("open_url".into())).with("url", Tag::String(u.into()))
}

/// `hover_event` builders (26.3 NBT shape).
pub fn hover_text(t: &Text) -> Tag {
    Tag::compound().with("action", Tag::String("show_text".into())).with("value", t.to_nbt())
}
pub fn hover_entity(type_id: &str, uuid: [i32; 4], name: Option<&Text>) -> Tag {
    let mut c = Tag::compound()
        .with("action", Tag::String("show_entity".into()))
        .with("id", Tag::String(type_id.into()))
        .with("uuid", Tag::IntArray(uuid.to_vec()));
    if let Some(n) = name {
        c = c.with("name", n.to_nbt());
    }
    c
}
pub fn hover_item(id: &str, count: i32, components: Option<Tag>) -> Tag {
    let mut c = Tag::compound().with("action", Tag::String("show_item".into())).with("id", Tag::String(id.into()));
    if count != 1 {
        c = c.with("count", Tag::Int(count));
    }
    if let Some(comp) = components {
        c = c.with("components", comp);
    }
    c
}

pub fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn write_tag_json(s: &mut String, tag: &Tag) {
    use std::fmt::Write;
    match tag {
        Tag::Byte(0) => s.push_str("false"),
        Tag::Byte(1) => s.push_str("true"),
        Tag::Byte(v) => {
            let _ = write!(s, "{v}");
        }
        Tag::Short(v) => {
            let _ = write!(s, "{v}");
        }
        Tag::Int(v) => {
            let _ = write!(s, "{v}");
        }
        Tag::Long(v) => {
            let _ = write!(s, "{v}");
        }
        Tag::Float(v) => {
            if v.is_finite() {
                let _ = write!(s, "{v}");
            } else {
                s.push_str("null");
            }
        }
        Tag::Double(v) => {
            if v.is_finite() {
                let _ = write!(s, "{v}");
            } else {
                s.push_str("null");
            }
        }
        Tag::String(v) => s.push_str(&json_str(v)),
        Tag::ByteArray(a) => {
            s.push('[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                let _ = write!(s, "{v}");
            }
            s.push(']');
        }
        Tag::IntArray(a) => {
            s.push('[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                let _ = write!(s, "{v}");
            }
            s.push(']');
        }
        Tag::LongArray(a) => {
            s.push('[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                let _ = write!(s, "{v}");
            }
            s.push(']');
        }
        Tag::List(l) => {
            s.push('[');
            for (i, v) in l.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                write_tag_json(s, v);
            }
            s.push(']');
        }
        Tag::Compound(c) => {
            s.push('{');
            for (i, (k, v)) in c.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                s.push_str(&json_str(k));
                s.push(':');
                write_tag_json(s, v);
            }
            s.push('}');
        }
    }
}

/// A component list as vanilla's codec builds it: plain literals are bare
/// strings, styled ones compounds. The NBT writer wraps a mixed list's
/// non-compound elements as `{"": value}`, like vanilla's NbtOps.
fn component_list(items: &[Text]) -> Tag {
    Tag::List(items.iter().map(Text::to_nbt).collect())
}

/// `TranslatableContents.with` list: bare `Primitive` items stay raw NBT
/// numbers/booleans (`PRIMITIVE_ARG_CODEC`), while other items encode as components.
fn with_component_list(items: &[Text]) -> Tag {
    Tag::List(
        items
            .iter()
            .map(|it| match it.bare_primitive() {
                Some(p) => p.to_nbt(),
                None => it.to_nbt(),
            })
            .collect(),
    )
}

#[inline]
fn with_item_tag_id(it: &Text) -> u8 {
    if it.is_plain_string() {
        nbt::STRING
    } else if let Some(p) = it.bare_primitive() {
        p.tag_id()
    } else {
        nbt::COMPOUND
    }
}

fn write_with_list_payload<W: Writer + ?Sized>(w: &mut W, items: &[Text]) {
    let first = items.first().map(with_item_tag_id).unwrap_or(nbt::END);
    let ty = if items.iter().all(|it| with_item_tag_id(it) == first) { first } else { nbt::COMPOUND };
    w.w_u8(ty);
    w.w_i32(items.len() as i32);
    for it in items {
        if ty == nbt::STRING {
            nbt::write_mutf8(w, &it.text);
        } else if ty != nbt::COMPOUND {
            if let Some(p) = it.bare_primitive() {
                p.write_payload(w);
            }
        } else if it.is_plain_string() {
            w.w_u8(nbt::STRING);
            nbt::write_mutf8(w, "");
            nbt::write_mutf8(w, &it.text);
            w.w_u8(nbt::END);
        } else if let Some(p) = it.bare_primitive() {
            w.w_u8(p.tag_id());
            nbt::write_mutf8(w, "");
            p.write_payload(w);
            w.w_u8(nbt::END);
        } else if it.is_raw_empty_key_wrapper() {
            w.w_u8(nbt::COMPOUND);
            nbt::write_mutf8(w, "");
            it.write_compound_payload(w);
            w.w_u8(nbt::END);
        } else {
            it.write_compound_payload(w);
        }
    }
}

fn write_component_list_payload<W: Writer + ?Sized>(w: &mut W, items: &[Text]) {
    let first = items.first().map(|it| if it.is_plain_string() || it.bare_primitive().is_some() { nbt::STRING } else { nbt::COMPOUND }).unwrap_or(nbt::END);
    let ty = if items.iter().all(|it| (if it.is_plain_string() || it.bare_primitive().is_some() { nbt::STRING } else { nbt::COMPOUND }) == first) {
        first
    } else {
        nbt::COMPOUND
    };
    w.w_u8(ty);
    w.w_i32(items.len() as i32);
    for it in items {
        if ty == nbt::STRING {
            if let Some(p) = it.bare_primitive() {
                nbt::write_mutf8(w, &p.to_plain_string());
            } else {
                nbt::write_mutf8(w, &it.text);
            }
        } else if it.is_plain_string() {
            w.w_u8(nbt::STRING);
            nbt::write_mutf8(w, "");
            nbt::write_mutf8(w, &it.text);
            w.w_u8(nbt::END);
        } else if let Some(p) = it.bare_primitive() {
            w.w_u8(nbt::STRING);
            nbt::write_mutf8(w, "");
            nbt::write_mutf8(w, &p.to_plain_string());
            w.w_u8(nbt::END);
        } else if it.is_raw_empty_key_wrapper() {
            w.w_u8(nbt::COMPOUND);
            nbt::write_mutf8(w, "");
            it.write_compound_payload(w);
            w.w_u8(nbt::END);
        } else {
            it.write_compound_payload(w);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::BytesMut;

    fn assert_matches_to_nbt(t: &Text) {
        let mut expected = BytesMut::new();
        t.to_nbt().write_network(&mut expected);
        let mut actual = BytesMut::new();
        t.write_network_nbt(&mut actual);
        assert_eq!(&actual[..], &expected[..], "mismatch for {t:?}");
    }

    #[test]
    fn write_network_nbt_matches_to_nbt_all_variants() {
        assert_matches_to_nbt(&Text::plain("hello world"));
        assert_matches_to_nbt(&Text::plain("Привет 😀\0!"));
        assert_matches_to_nbt(&Text::empty());

        let mut styled = Text::plain("Styled")
            .color("gold")
            .bold()
            .italic()
            .underlined()
            .insertion("/give")
            .on_click(click_run("/say hi"))
            .on_hover(hover_text(&Text::plain("tip").color("gray")));
        styled.strikethrough = Some(false);
        styled.obfuscated = Some(true);
        styled.font = Some("minecraft:uniform".into());
        styled.shadow_color = Some(0x11223344);
        assert_matches_to_nbt(&styled);

        let mut tr = Text::tr("chat.type.text", vec![Text::plain("Alice"), Text::plain("Hi").color("green")]);
        if let Content::Translate { ref mut fallback, .. } = tr.content {
            *fallback = Some("<%s> %s".into());
        }
        assert_matches_to_nbt(&tr);

        assert_matches_to_nbt(&Text { content: Content::Keybind("key.jump".into()), ..Default::default() }.color("aqua"));

        // Plain-only extra list, compound-only extra list, mixed extra list, and empty-key wrapper.
        assert_matches_to_nbt(&Text::plain("root").push(Text::plain("a")).push(Text::plain("b")));
        assert_matches_to_nbt(&Text::plain("root").push(Text::plain("a").bold()).push(Text::plain("b").italic()));
        assert_matches_to_nbt(&Text::plain("root").push(Text::plain("a")).push(Text::plain("b").color("red")));

        let raw_single = Text { content: Content::Raw(vec![("".into(), Tag::Int(7))]), ..Default::default() };
        assert_matches_to_nbt(&raw_single);
        assert_matches_to_nbt(&Text::plain("wrap").push(raw_single.clone()).push(Text::plain("tail")));
        assert_matches_to_nbt(&Text {
            content: Content::Raw(vec![("score".into(), Tag::compound().with("name", Tag::String("Steve".into())))]),
            ..Default::default()
        });

        // Primitive translate.with args: homogeneous Int list and mixed [Int, Int, Int, Compound].
        let tr_ints = Text::tr("commands.time.query", vec![42i32.into_text_arg()]);
        assert_matches_to_nbt(&tr_ints);
        assert_eq!(tr_ints.to_nbt().get("with"), Some(&Tag::List(vec![Tag::Int(42)])));
        let tr_mixed = Text::tr(
            "commands.data.block.query",
            vec![1i32.into_text_arg(), 64i32.into_text_arg(), (-3i32).into_text_arg(), Text::plain("x").color("gold")],
        );
        assert_matches_to_nbt(&tr_mixed);
        assert_eq!(tr_mixed.plain_string(), "commands.data.block.query[1, 64, -3, x]");
        let tr_types = Text::tr(
            "k",
            vec![true.into_text_arg(), 9i64.into_text_arg(), 1.5f32.into_text_arg(), 2.25f64.into_text_arg()],
        );
        assert_matches_to_nbt(&tr_types);
        assert_eq!(tr_types.to_json(), r#"{"translate":"k","with":[true,9,1.5,2.25]}"#);
    }

    #[test]
    fn to_json_serializes_click_hover_and_raw() {
        let interactive = Text::plain("Click")
            .color("aqua")
            .on_click(click_run("/say hi"))
            .on_hover(hover_text(&Text::plain("Tip").bold()));
        assert_eq!(
            interactive.to_json(),
            r#"{"text":"Click","color":"aqua","click_event":{"action":"run_command","command":"/say hi"},"hover_event":{"action":"show_text","value":{"text":"Tip","bold":true}}}"#
        );

        let with_entity = Text::plain("Player").on_hover(hover_entity("minecraft:player", [1, 2, 3, 4], Some(&Text::plain("Steve"))));
        assert_eq!(
            with_entity.to_json(),
            r#"{"text":"Player","hover_event":{"action":"show_entity","id":"minecraft:player","uuid":[1,2,3,4],"name":"Steve"}}"#
        );

        let with_item = Text::plain("Sword").on_hover(hover_item(
            "minecraft:diamond_sword",
            2,
            Some(Tag::compound().with("minecraft:enchantment_glint_override", Tag::Byte(1))),
        ));
        assert_eq!(
            with_item.to_json(),
            r#"{"text":"Sword","hover_event":{"action":"show_item","id":"minecraft:diamond_sword","count":2,"components":{"minecraft:enchantment_glint_override":true}}}"#
        );

        let raw = Text {
            content: Content::Raw(vec![(
                "score".into(),
                Tag::compound().with("name", Tag::String("Steve".into())).with("objective", Tag::String("pts".into())),
            )]),
            ..Default::default()
        }
        .color("gold");
        assert_eq!(raw.to_json(), r#"{"score":{"name":"Steve","objective":"pts"},"color":"gold"}"#);

        let empty_raw_styled = Text { content: Content::Raw(vec![]), ..Default::default() }.bold();
        assert_eq!(empty_raw_styled.to_json(), r#"{"bold":true}"#);
    }

    #[test]
    #[ignore]
    fn bench_text_write_network_nbt_50k() {
        use std::hint::black_box;
        use std::time::Instant;

        let samples = [
            Text::plain("Player1 joined the game").color("yellow"),
            Text::tr(
                "chat.type.text",
                vec![
                    Text::plain("Steve").on_hover(hover_entity("minecraft:player", [1, 2, 3, 4], Some(&Text::plain("Steve")))),
                    Text::plain("Hello server! ").push(Text::plain("[Item]").color("aqua").bold()),
                ],
            ),
            Text::plain("Plain actionbar status"),
            Text::plain("Warning: TPS check")
                .color("red")
                .bold()
                .on_click(click_suggest("/tps"))
                .on_hover(hover_text(&Text::plain("Click to run /tps"))),
        ];

        let mut buf = BytesMut::with_capacity(512);
        let t0 = Instant::now();
        let mut bytes_old = 0usize;
        for i in 0..50_000usize {
            buf.clear();
            black_box(&samples[i & 3]).to_nbt().write_network(&mut buf);
            bytes_old += buf.len();
        }
        let old_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        let mut bytes_new = 0usize;
        for i in 0..50_000usize {
            buf.clear();
            black_box(&samples[i & 3]).write_network_nbt(&mut buf);
            bytes_new += buf.len();
        }
        let new_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(bytes_old, bytes_new);
        println!(
            "bench_text_write_network_nbt_50k: old={old_ms:.3}ms new={new_ms:.3}ms speedup={:.2}x (bytes={bytes_new})",
            old_ms / new_ms.max(1e-6)
        );
    }
}
