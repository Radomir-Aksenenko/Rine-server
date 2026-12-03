//! `component` and `style` arguments: SNBT checked against the text
//! component / style codecs (`ComponentArgument`, `StyleArgument`,
//! `ComponentSerialization`, `Style.Serializer`). Resolution (selectors,
//! scores, nbt) is done by the server.
//!
//! Validation uses an explicit iterative work-stack (no mutual recursion
//! cycle between component/style/hover/content helpers) and validates nested
//! selector strings, NBT paths/data sources, item templates, entity types,
//! UUIDs, font descriptions, and dialog references.

use super::block::parse_id;
use crate::error::{lit, CmdError, CmdResult};
use crate::reader::Reader;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;

type Fields = [(String, Tag)];

const NAMED_COLORS: [&str; 16] = [
    "black", "dark_blue", "dark_green", "dark_aqua", "dark_red", "dark_purple", "gold", "gray", "dark_gray", "blue", "green", "aqua", "red",
    "light_purple", "yellow", "white",
];

/// `component`: one SNBT tag that is a well-formed text component.
pub fn parse_component(r: &mut Reader) -> CmdResult<Tag> {
    let start = r.cursor;
    let tag = super::snbt::parse_tag(r)?;
    if let Err(msg) = validate_component(&tag) {
        return Err(CmdError::at_cursor(Text::tr("argument.component.invalid", vec![lit(msg)]), r, start));
    }
    Ok(tag)
}

/// `style`: one SNBT tag that is a valid `Style` compound.
pub fn parse_style(r: &mut Reader) -> CmdResult<Tag> {
    let start = r.cursor;
    let tag = super::snbt::parse_tag(r)?;
    let res = match &tag {
        Tag::Compound(f) => {
            let mut pending = Vec::new();
            validate_style_fields(f, &mut pending).and_then(|()| drain_pending(pending))
        }
        _ => Err("Not a map".to_string()),
    };
    if let Err(msg) = res {
        return Err(CmdError::at_cursor(Text::tr("argument.style.invalid", vec![lit(msg)]), r, start));
    }
    Ok(tag)
}

/// `ComponentSerialization.CODEC`: a string, a non-empty list of
/// components, or a compound (contents, `extra`, style).
pub fn validate_component(t: &Tag) -> Result<(), String> {
    drain_pending(vec![t])
}

/// Iterative validator draining all nested component tags without recursion cycles.
fn drain_pending(mut stack: Vec<&Tag>) -> Result<(), String> {
    while let Some(cur) = stack.pop() {
        match cur {
            Tag::String(_) => {}
            Tag::List(items) => {
                if items.is_empty() {
                    return Err("Empty component list".into());
                }
                for item in items.iter().rev() {
                    stack.push(item);
                }
            }
            Tag::Compound(f) => {
                validate_contents_into(f, &mut stack)?;
                validate_extra_into(f, &mut stack)?;
                validate_style_fields(f, &mut stack)?;
            }
            _ => return Err("Not a valid text component".into()),
        }
    }
    Ok(())
}

fn get<'a>(f: &'a Fields, key: &str) -> Option<&'a Tag> {
    f.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn as_str(t: &Tag) -> Option<&str> {
    match t {
        Tag::String(s) => Some(s),
        _ => None,
    }
}

fn is_numeric(t: &Tag) -> bool {
    matches!(t, Tag::Byte(_) | Tag::Short(_) | Tag::Int(_) | Tag::Long(_) | Tag::Float(_) | Tag::Double(_))
}

/// Integer value of an integral tag (`POSITIVE_INT` style checks).
fn as_integer(t: &Tag) -> Option<i64> {
    match t {
        Tag::Byte(v) => Some(*v as i64),
        Tag::Short(v) => Some(*v as i64),
        Tag::Int(v) => Some(*v as i64),
        Tag::Long(v) => Some(*v),
        _ => None,
    }
}

/// A required string field.
fn req_str<'a>(f: &'a Fields, key: &str) -> Result<&'a str, String> {
    get(f, key).and_then(as_str).ok_or_else(|| format!("'{key}' is missing or not a string"))
}

fn validate_selector_str(raw: &str) -> Result<(), String> {
    let mut r = Reader::new(raw);
    super::selector::parse_selector(&mut r, true).map_err(|e| format!("Invalid selector: {raw}: {}", crate::lang::plain(&e.msg)))?;
    if r.can_read() {
        return Err(format!("Invalid selector: {raw}: trailing input"));
    }
    Ok(())
}

fn validate_nbt_path_str(raw: &str) -> Result<(), String> {
    let mut r = Reader::new(raw);
    super::nbt_path::parse(&mut r).map_err(|e| format!("Invalid NBT path: {raw}: {}", crate::lang::plain(&e.msg)))?;
    if r.can_read() {
        return Err(format!("Invalid NBT path: {raw}: trailing input"));
    }
    Ok(())
}

fn validate_block_pos_str(raw: &str) -> Result<(), String> {
    let mut r = Reader::new(raw);
    super::coords::parse_block_pos(&mut r).map_err(|e| format!("Invalid block position: {raw}: {}", crate::lang::plain(&e.msg)))?;
    if r.can_read() {
        return Err(format!("Invalid block position: {raw}: trailing input"));
    }
    Ok(())
}

/// The content of a component: `type` picks one, otherwise the first
/// content codec that accepts the compound wins (`FuzzyCodec`).
fn validate_contents_into<'a>(f: &'a Fields, pending: &mut Vec<&'a Tag>) -> Result<(), String> {
    if let Some(ty) = get(f, "type") {
        let ty = as_str(ty).ok_or_else(|| "'type' is not a string".to_string())?;
        return match ty {
            "text" => req_str(f, "text").map(|_| ()),
            "translatable" => content_translatable(f, pending),
            "keybind" => req_str(f, "keybind").map(|_| ()),
            "score" => content_score(f),
            "selector" => content_selector(f, pending),
            "nbt" => content_nbt(f),
            "object" => content_object(f, pending),
            other => Err(format!("Unknown component type '{other}'")),
        };
    }
    let mark = pending.len();
    if req_str(f, "text").is_ok() {
        return Ok(());
    }
    if content_translatable(f, pending).is_ok() {
        return Ok(());
    }
    pending.truncate(mark);
    if req_str(f, "keybind").is_ok() {
        return Ok(());
    }
    if content_score(f).is_ok() {
        return Ok(());
    }
    if content_selector(f, pending).is_ok() {
        return Ok(());
    }
    pending.truncate(mark);
    if content_nbt(f).is_ok() {
        return Ok(());
    }
    if content_object(f, pending).is_ok() {
        return Ok(());
    }
    pending.truncate(mark);
    Err("No matching codec found".into())
}

fn content_translatable<'a>(f: &'a Fields, pending: &mut Vec<&'a Tag>) -> Result<(), String> {
    req_str(f, "translate")?;
    // `fallback` is lenient in vanilla: a wrong type is ignored.
    match get(f, "with") {
        None => Ok(()),
        Some(Tag::List(args)) => {
            for a in args {
                match a {
                    Tag::String(_) => {}
                    t if is_numeric(t) => {}
                    other => pending.push(other),
                }
            }
            Ok(())
        }
        Some(_) => Err("'with' is not a list".into()),
    }
}

fn content_score(f: &Fields) -> Result<(), String> {
    match get(f, "score") {
        Some(Tag::Compound(s)) => {
            let name = req_str(s, "name")?;
            if name.starts_with('@') {
                validate_selector_str(name)?;
            }
            req_str(s, "objective")?;
            Ok(())
        }
        _ => Err("'score' is missing or not a compound".into()),
    }
}

fn content_selector<'a>(f: &'a Fields, pending: &mut Vec<&'a Tag>) -> Result<(), String> {
    let sel = req_str(f, "selector")?;
    validate_selector_str(sel)?;
    if let Some(sep) = get(f, "separator") {
        pending.push(sep);
    }
    Ok(())
}

fn content_nbt(f: &Fields) -> Result<(), String> {
    let path = req_str(f, "nbt")?;
    validate_nbt_path_str(path)?;
    // interpret/plain/separator are lenient in vanilla: bad values are dropped.
    let flag = |k: &str| get(f, k).is_some_and(|t| matches!(t, Tag::Byte(v) if *v != 0) || matches!(t, Tag::Int(v) if *v != 0));
    if flag("interpret") && flag("plain") {
        return Err("'interpret' and 'plain' flags can't be both on".into());
    }
    match get(f, "source").and_then(as_str) {
        Some("block") => validate_block_pos_str(req_str(f, "block")?),
        Some("entity") => validate_selector_str(req_str(f, "entity")?),
        Some("storage") => {
            let id = req_str(f, "storage")?;
            parse_id(id).ok_or_else(|| format!("Invalid storage identifier '{id}'")).map(|_| ())
        }
        Some(other) => Err(format!("Unknown nbt source '{other}'")),
        None => {
            if let Ok(b) = req_str(f, "block") {
                validate_block_pos_str(b)
            } else if let Ok(e) = req_str(f, "entity") {
                validate_selector_str(e)
            } else if let Ok(s) = req_str(f, "storage") {
                parse_id(s).ok_or_else(|| format!("Invalid storage identifier '{s}'")).map(|_| ())
            } else {
                Err("No nbt source (block, entity or storage)".into())
            }
        }
    }
}

fn validate_resolvable_profile(t: &Tag) -> Result<(), String> {
    match t {
        Tag::String(s) if !s.is_empty() && s.len() <= 16 => Ok(()),
        Tag::String(s) => Err(format!("Invalid player name '{s}'")),
        Tag::Compound(c) => {
            if let Some(n) = get(c, "name") {
                let s = as_str(n).ok_or_else(|| "'name' is not a string".to_string())?;
                if s.is_empty() || s.len() > 16 {
                    return Err(format!("Invalid player name '{s}'"));
                }
            }
            if let Some(id) = get(c, "id") {
                validate_uuid_tag(id)?;
            }
            if get(c, "name").is_none() && get(c, "id").is_none() && get(c, "properties").is_none() && get(c, "texture").is_none() {
                return Err("'player' profile has no name, id or properties".into());
            }
            Ok(())
        }
        _ => Err("'player' is not a profile".into()),
    }
}

/// `object` contents: `atlas` (sprite id) or `player`, plus `fallback`.
fn content_object<'a>(f: &'a Fields, pending: &mut Vec<&'a Tag>) -> Result<(), String> {
    match get(f, "object").and_then(as_str) {
        Some("atlas") => {
            let sp = req_str(f, "sprite")?;
            if parse_id(sp).is_none() {
                return Err(format!("Invalid sprite identifier '{sp}'"));
            }
        }
        Some("player") => match get(f, "player") {
            Some(p) => validate_resolvable_profile(p)?,
            None => return Err("'player' is missing".into()),
        },
        Some(other) => return Err(format!("Unknown object type '{other}'")),
        None => {
            if let Ok(sp) = req_str(f, "sprite") {
                if parse_id(sp).is_none() {
                    return Err(format!("Invalid sprite identifier '{sp}'"));
                }
            } else if let Some(p) = get(f, "player") {
                validate_resolvable_profile(p)?;
            } else {
                return Err("No object type".into());
            }
        }
    }
    if let Some(fb) = get(f, "fallback") {
        pending.push(fb);
    }
    Ok(())
}

fn validate_extra_into<'a>(f: &'a Fields, pending: &mut Vec<&'a Tag>) -> Result<(), String> {
    match get(f, "extra") {
        None => Ok(()),
        Some(Tag::List(items)) if !items.is_empty() => {
            for item in items.iter().rev() {
                pending.push(item);
            }
            Ok(())
        }
        Some(Tag::List(_)) => Err("'extra' is an empty list".into()),
        Some(_) => Err("'extra' is not a list".into()),
    }
}

/// `Style.Serializer.MAP_CODEC`: every field is strict when present.
fn validate_style_fields<'a>(f: &'a Fields, pending: &mut Vec<&'a Tag>) -> Result<(), String> {
    if let Some(t) = get(f, "color") {
        let s = as_str(t).ok_or_else(|| "'color' is not a string".to_string())?;
        if !valid_color(s) {
            return Err(format!("Invalid color '{s}'"));
        }
    }
    if let Some(t) = get(f, "shadow_color") {
        let ok = is_numeric(t) || matches!(t, Tag::List(l) if l.len() == 4 && l.iter().all(is_numeric));
        if !ok {
            return Err("'shadow_color' is not a color".into());
        }
    }
    for key in ["bold", "italic", "underlined", "strikethrough", "obfuscated"] {
        if let Some(t) = get(f, key) {
            if !is_numeric(t) {
                return Err(format!("'{key}' is not a boolean"));
            }
        }
    }
    if let Some(t) = get(f, "click_event") {
        validate_click(t)?;
    }
    if let Some(t) = get(f, "hover_event") {
        validate_hover(t, pending)?;
    }
    if let Some(t) = get(f, "insertion") {
        if as_str(t).is_none() {
            return Err("'insertion' is not a string".into());
        }
    }
    if let Some(t) = get(f, "font") {
        validate_font(t)?;
    }
    Ok(())
}

fn validate_font(t: &Tag) -> Result<(), String> {
    match t {
        Tag::String(s) if parse_id(s).is_some() => Ok(()),
        Tag::Compound(c) => {
            if let Some(sp) = get(c, "sprite").and_then(as_str) {
                if parse_id(sp).is_none() {
                    return Err(format!("Invalid font sprite '{sp}'"));
                }
                if let Some(a) = get(c, "atlas").and_then(as_str) {
                    if parse_id(a).is_none() {
                        return Err(format!("Invalid font atlas '{a}'"));
                    }
                }
                return Ok(());
            }
            if let Some(p) = get(c, "player") {
                return validate_resolvable_profile(p);
            }
            if let Some(id) = get(c, "id").and_then(as_str) {
                if parse_id(id).is_some() {
                    return Ok(());
                }
            }
            Err("Invalid font compound".into())
        }
        _ => Err("'font' is not a valid identifier".into()),
    }
}

/// `TextColor.parseColor`: a colour name or `#rrggbb`.
fn valid_color(s: &str) -> bool {
    match s.strip_prefix('#') {
        Some(hex) => u32::from_str_radix(hex, 16).is_ok_and(|v| v <= 0xFF_FFFF),
        None => NAMED_COLORS.contains(&s),
    }
}

fn validate_uuid_tag(t: &Tag) -> Result<(), String> {
    match t {
        Tag::IntArray(a) if a.len() == 4 => Ok(()),
        Tag::String(s) => {
            if s.len() <= 36 && s.split('-').count() == 5 && s.split('-').all(|p| !p.is_empty() && i64::from_str_radix(p, 16).is_ok()) {
                Ok(())
            } else {
                Err(format!("Invalid UUID '{s}'"))
            }
        }
        _ => Err("'uuid' is not a valid UUID".into()),
    }
}

/// Minimal shape check for inline `show_dialog` compounds (avoids a cycle with `args::misc`).
fn validate_dialog_shape(f: &Fields) -> Result<(), String> {
    let ty = req_str(f, "type")?;
    let short = ty.strip_prefix("minecraft:").unwrap_or(ty);
    if !matches!(short, "notice" | "confirmation" | "multi_action" | "server_links" | "dialog_list") {
        return Err(format!("Unknown dialog type '{ty}'"));
    }
    if get(f, "title").is_none() {
        return Err("'title' is missing in dialog".into());
    }
    Ok(())
}

/// Minimal shape check for `show_item.components` map (avoids a cycle with `args::item`).
fn validate_item_components_map(t: &Tag) -> Result<(), String> {
    let Tag::Compound(entries) = t else {
        return Err("'components' is not a compound".into());
    };
    for (k, _) in entries {
        let key = k.strip_prefix('!').unwrap_or(k);
        let norm = parse_id(key).ok_or_else(|| format!("Invalid component id '{k}'"))?;
        if matches!(
            norm.as_str(),
            "minecraft:creative_slot_lock" | "minecraft:additional_trade_cost" | "minecraft:map_post_processing"
        ) || rine_data::get().registries.id("minecraft:data_component_type", &norm).is_none()
        {
            return Err(format!("Unknown component '{norm}'"));
        }
    }
    Ok(())
}

/// `ClickEvent.CODEC`, dispatched on `action`.
fn validate_click(t: &Tag) -> Result<(), String> {
    let Tag::Compound(f) = t else {
        return Err("'click_event' is not a compound".into());
    };
    let action = get(f, "action").and_then(as_str).ok_or_else(|| "'click_event' has no action".to_string())?;
    match action {
        "open_url" => {
            let url = req_str(f, "url")?;
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err(format!("Invalid URL protocol in '{url}'"));
            }
            Ok(())
        }
        // Not allowed from the server (`allowFromServer` is false).
        "open_file" => Err("Action 'open_file' is not allowed".into()),
        "run_command" | "suggest_command" => req_str(f, "command").map(|_| ()),
        "change_page" => match get(f, "page").and_then(as_integer) {
            Some(p) if p >= 1 => Ok(()),
            _ => Err("'page' is not a positive integer".into()),
        },
        "copy_to_clipboard" => req_str(f, "value").map(|_| ()),
        "show_dialog" => match get(f, "dialog") {
            Some(Tag::String(s)) if parse_id(s).is_some() => Ok(()),
            Some(Tag::Compound(df)) => validate_dialog_shape(df),
            Some(_) => Err("'dialog' is not a valid dialog reference".into()),
            None => Err("'dialog' is missing".into()),
        },
        "custom" => {
            let id = req_str(f, "id")?;
            parse_id(id).ok_or_else(|| format!("Invalid custom click id '{id}'")).map(|_| ())
        }
        other => Err(format!("Unknown click action '{other}'")),
    }
}

/// `HoverEvent.CODEC`, dispatched on `action`.
fn validate_hover<'a>(t: &'a Tag, pending: &mut Vec<&'a Tag>) -> Result<(), String> {
    let Tag::Compound(f) = t else {
        return Err("'hover_event' is not a compound".into());
    };
    let action = get(f, "action").and_then(as_str).ok_or_else(|| "'hover_event' has no action".to_string())?;
    match action {
        "show_text" => match get(f, "value") {
            Some(v) => {
                pending.push(v);
                Ok(())
            }
            None => Err("'value' is missing".into()),
        },
        "show_item" => {
            let raw_id = req_str(f, "id")?;
            let norm = parse_id(raw_id).ok_or_else(|| format!("Invalid item id '{raw_id}'"))?;
            if norm == "minecraft:air" || rine_data::get().registries.id("minecraft:item", &norm).is_none() {
                return Err(format!("Unknown item '{norm}'"));
            }
            if let Some(cnt) = get(f, "count") {
                match as_integer(cnt) {
                    Some(n) if (1..=99).contains(&n) => {}
                    _ => return Err("'count' must be in range [1, 99]".into()),
                }
            }
            if let Some(comps) = get(f, "components") {
                validate_item_components_map(comps)?;
            }
            Ok(())
        }
        "show_entity" => {
            let raw_id = req_str(f, "id")?;
            let norm = parse_id(raw_id).ok_or_else(|| format!("Invalid entity type '{raw_id}'"))?;
            if rine_data::get().registries.id("minecraft:entity_type", &norm).is_none() {
                return Err(format!("Unknown entity type '{norm}'"));
            }
            match get(f, "uuid") {
                Some(u) => validate_uuid_tag(u)?,
                None => return Err("'uuid' is missing".into()),
            }
            if let Some(name) = get(f, "name") {
                pending.push(name);
            }
            Ok(())
        }
        other => Err(format!("Unknown hover action '{other}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(fields: Vec<(&str, Tag)>) -> Tag {
        Tag::Compound(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    fn s(v: &str) -> Tag {
        Tag::String(v.to_string())
    }

    fn ok(t: Tag) {
        rine_data::init();
        if let Err(e) = validate_component(&t) {
            panic!("{t:?} should be valid: {e}");
        }
    }

    fn bad(t: Tag) {
        rine_data::init();
        assert!(validate_component(&t).is_err(), "{t:?} should be invalid");
    }

    #[test]
    fn roots() {
        ok(s(""));
        ok(Tag::List(vec![s("a"), c(vec![("text", s("b"))])]));
        bad(Tag::List(vec![]));
        bad(Tag::Int(3));
        bad(c(vec![]));
        bad(c(vec![("bold", Tag::Byte(1))]));
    }

    #[test]
    fn contents() {
        ok(c(vec![("text", s("hi"))]));
        bad(c(vec![("text", Tag::Int(5))]));
        ok(c(vec![("translate", s("a.b")), ("with", Tag::List(vec![s("x"), Tag::Int(3), c(vec![("text", s("y"))])]))]));
        bad(c(vec![("translate", Tag::Int(1))]));
        bad(c(vec![("translate", s("a")), ("with", s("not a list"))]));
        ok(c(vec![("translate", s("a")), ("fallback", Tag::Int(1))]));
        ok(c(vec![("keybind", s("key.jump"))]));
        ok(c(vec![("score", c(vec![("name", s("a")), ("objective", s("b"))]))]));
        bad(c(vec![("score", c(vec![("name", s("a"))]))]));
        ok(c(vec![("selector", s("@a")), ("separator", s(", "))]));
        bad(c(vec![("selector", s("@z"))]));
        ok(c(vec![("nbt", s("x")), ("storage", s("minecraft:foo"))]));
        bad(c(vec![("nbt", s("x[")), ("storage", s("minecraft:foo"))]));
        bad(c(vec![("nbt", s("x"))]));
        bad(c(vec![("nbt", s("x")), ("block", s("~ ~ ~")), ("interpret", Tag::Byte(1)), ("plain", Tag::Byte(1))]));
        ok(c(vec![("object", s("atlas")), ("sprite", s("minecraft:item/stone"))]));
        ok(c(vec![("object", s("player")), ("player", c(vec![("name", s("Steve"))]))]));
        ok(c(vec![("sprite", s("minecraft:item/stone"))]));
        bad(c(vec![("object", s("nope"))]));
    }

    #[test]
    fn explicit_type() {
        ok(c(vec![("type", s("text")), ("text", s("a"))]));
        bad(c(vec![("type", s("text")), ("translate", s("a"))]));
        bad(c(vec![("type", s("bogus")), ("text", s("a"))]));
        bad(c(vec![("type", Tag::Int(1)), ("text", s("a"))]));
    }

    #[test]
    fn extra_and_style() {
        ok(c(vec![("text", s("a")), ("extra", Tag::List(vec![s("b")]))]));
        bad(c(vec![("text", s("a")), ("extra", Tag::List(vec![]))]));
        bad(c(vec![("text", s("a")), ("extra", s("b"))]));
        ok(c(vec![("text", s("a")), ("color", s("red")), ("bold", Tag::Byte(1)), ("insertion", s("x"))]));
        ok(c(vec![("text", s("a")), ("color", s("#ff00aa"))]));
        bad(c(vec![("text", s("a")), ("color", s("#ff00zz"))]));
        bad(c(vec![("text", s("a")), ("color", s("nope"))]));
        bad(c(vec![("text", s("a")), ("color", s("#1000000"))]));
        bad(c(vec![("text", s("a")), ("bold", s("yes"))]));
        ok(c(vec![("text", s("a")), ("font", s("minecraft:default"))]));
        bad(c(vec![("text", s("a")), ("font", s("Bad Font"))]));
        ok(c(vec![("text", s("a")), ("shadow_color", Tag::Int(-1))]));
    }

    #[test]
    fn events() {
        let click = |f: Vec<(&str, Tag)>| c(vec![("text", s("a")), ("click_event", c(f))]);
        ok(click(vec![("action", s("open_url")), ("url", s("https://example.com"))]));
        ok(click(vec![("action", s("run_command")), ("command", s("/list"))]));
        ok(click(vec![("action", s("change_page")), ("page", Tag::Int(2))]));
        bad(click(vec![("action", s("change_page")), ("page", Tag::Int(0))]));
        bad(click(vec![("action", s("open_file")), ("path", s("/tmp"))]));
        bad(click(vec![("action", s("explode")), ("command", s("/list"))]));
        bad(click(vec![("command", s("/list"))]));

        let hover = |f: Vec<(&str, Tag)>| c(vec![("text", s("a")), ("hover_event", c(f))]);
        ok(hover(vec![("action", s("show_text")), ("value", s("tip"))]));
        bad(hover(vec![("action", s("show_text"))]));
        ok(hover(vec![("action", s("show_item")), ("id", s("minecraft:stone")), ("count", Tag::Int(5))]));
        bad(hover(vec![("action", s("show_item")), ("id", s("minecraft:nope"))]));
        bad(hover(vec![("action", s("show_item")), ("id", s("minecraft:stone")), ("count", Tag::Int(0))]));
        ok(hover(vec![("action", s("show_entity")), ("id", s("minecraft:pig")), ("uuid", Tag::IntArray(vec![0, 0, 0, 0]))]));
        bad(hover(vec![("action", s("show_entity")), ("id", s("minecraft:pig"))]));
        bad(hover(vec![("action", s("show_entity")), ("id", s("minecraft:bogus_mob")), ("uuid", Tag::IntArray(vec![0, 0, 0, 0]))]));
    }

    #[test]
    fn style_argument_shape() {
        let ok1 = [("color".to_string(), s("gold"))];
        let bad1 = [("color".to_string(), Tag::Int(1))];
        assert!(validate_style_fields(&ok1, &mut Vec::new()).is_ok());
        assert!(validate_style_fields(&[], &mut Vec::new()).is_ok());
        assert!(validate_style_fields(&bad1, &mut Vec::new()).is_err());
    }
}
