//! What `press` and `type` send: a key, or a chord of one with modifiers, as
//! the events a person's keyboard makes.
//!
//! chromiumoxide's layout table names the keys but gives only Enter a text, and
//! a key event without one inserts nothing: `press` of `5` reached a page's
//! `keydown` handler and typed no 5. Here a key that is a character has that
//! character as its text, unless a modifier makes it a command.

use chromiumoxide::cdp::browser_protocol::input::{DispatchKeyEventParams, DispatchKeyEventType};
use chromiumoxide::keys::{KeyDefinition, USKEYBOARD_LAYOUT};
use sc_error::{Error, Result};

/// The modifier keys: the name a page sees, the names a chord may use, and the
/// bit CDP gives it.
const MODIFIERS: [(&str, &[&str], i64); 4] = [
    ("Alt", &["alt", "option"], 1),
    ("Control", &["control", "ctrl"], 2),
    ("Meta", &["meta", "cmd", "command"], 4),
    ("Shift", &["shift"], 8),
];

const SHIFT: i64 = 8;

/// What Shift makes of the keys that are not letters, on a US keyboard.
const SHIFTED: &str = "1!2@3#4$5%6^7&8*9(0)-_=+[{]}\\|;:'\",<.>/?`~";

/// A key to press while its modifiers are held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Chord {
    /// The modifiers' names, in the order they go down.
    modifiers: Vec<&'static str>,
    key: Key,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    key: String,
    code: &'static str,
    key_code: i64,
    text: Option<String>,
}

/// The layout's entry for `key`: a character's as it is, a named key's in any
/// case, and the main keyboard's rather than the number pad's.
fn definition(key: &str) -> Option<&'static KeyDefinition> {
    let is_char = key.chars().count() == 1;
    let mut found = USKEYBOARD_LAYOUT.iter().filter(|k| match is_char {
        true => k.key == key,
        false => k.key.eq_ignore_ascii_case(key),
    });
    let first = found.next()?;
    if !first.code.starts_with("Numpad") {
        return Some(first);
    }
    Some(
        found
            .find(|k| !k.code.starts_with("Numpad"))
            .unwrap_or(first),
    )
}

/// The character Shift and the key for `c` give.
fn shifted(c: char) -> char {
    let pairs: Vec<char> = SHIFTED.chars().collect();
    pairs
        .chunks(2)
        .find(|pair| pair[0] == c)
        .map_or_else(|| c.to_ascii_uppercase(), |pair| pair[1])
}

impl Key {
    fn new(name: &str, modifiers: i64) -> Option<Key> {
        let definition = definition(name)?;
        let mut key = definition.key.to_owned();
        if let (Some(c), None) = (key.chars().next(), key.chars().nth(1)) {
            if modifiers & SHIFT != 0 {
                key = shifted(c).to_string();
            }
        }
        // Control+a selects all and types no "a"; Shift+a types "A".
        let types = modifiers & !SHIFT == 0;
        let text = match key.chars().count() {
            1 if types => Some(key.clone()),
            1 => None,
            _ => definition.text.filter(|_| types).map(str::to_owned),
        };
        Some(Key {
            key,
            code: definition.code,
            key_code: definition.key_code,
            text,
        })
    }

    fn event(
        &self,
        kind: DispatchKeyEventType,
        modifiers: i64,
        command: Option<&str>,
    ) -> Result<DispatchKeyEventParams> {
        let mut event = DispatchKeyEventParams::builder()
            .r#type(kind)
            .key(self.key.as_str())
            .code(self.code)
            .modifiers(modifiers)
            .windows_virtual_key_code(self.key_code)
            .native_virtual_key_code(self.key_code);
        if let Some(command) = command {
            event = event.command(command);
        }
        event.build().map_err(Error::msg)
    }

    /// The key going down.
    fn down(&self, modifiers: i64, command: Option<&str>) -> Result<DispatchKeyEventParams> {
        // `keyDown` is for a key with a text; one without is a `rawKeyDown`,
        // whose default action (moving the caret, pasting) still happens.
        let Some(text) = &self.text else {
            return self.event(DispatchKeyEventType::RawKeyDown, modifiers, command);
        };
        let mut event = self.event(DispatchKeyEventType::KeyDown, modifiers, command)?;
        event.text = Some(text.clone());
        event.unmodified_text = Some(text.clone());
        Ok(event)
    }

    fn up(&self, modifiers: i64) -> Result<DispatchKeyEventParams> {
        self.event(DispatchKeyEventType::KeyUp, modifiers, None)
    }
}

/// The modifier `name` names: its key's name and bit.
fn modifier(name: &str) -> Option<(&'static str, i64)> {
    MODIFIERS
        .iter()
        .find(|(_, names, _)| names.iter().any(|n| n.eq_ignore_ascii_case(name)))
        .map(|(key, _, bit)| (*key, *bit))
}

impl std::str::FromStr for Chord {
    type Err = Error;

    /// `Enter`, `5`, `Control+z`, `Control+Shift+ArrowDown`, `Shift++`.
    fn from_str(text: &str) -> Result<Chord> {
        let text = if text == " " { text } else { text.trim() };
        // A last `+` is the key itself.
        let (held, name) = match text.strip_suffix('+') {
            Some("") => (None, "+"),
            Some(rest) => (Some(rest.strip_suffix('+').unwrap_or(rest)), "+"),
            None => match text.rsplit_once('+') {
                Some((held, name)) => (Some(held), name),
                None => (None, text),
            },
        };
        let unknown = |name: &str| {
            Error::invalid(format!(
                "`{name}` is not a key name; use one like Enter, Tab, Escape, Backspace, \
                 ArrowDown or a character, with modifiers before it as in Control+z or \
                 Shift+ArrowDown (Control, Shift, Alt, Meta). `type` types text"
            ))
        };
        let mut modifiers = Vec::new();
        let mut bits = 0;
        for name in held.into_iter().flat_map(|held| held.split('+')) {
            let (key, bit) = modifier(name.trim()).ok_or_else(|| unknown(text))?;
            if bits & bit == 0 {
                modifiers.push(key);
                bits |= bit;
            }
        }
        let name = if name == " " { name } else { name.trim() };
        // `Ctrl` alone is the key a page calls `Control`.
        let name = match (name, modifier(name)) {
            ("Space" | "space", _) => " ",
            (_, Some((key, _))) => key,
            (name, None) => name,
        };
        let key = Key::new(name, bits).ok_or_else(|| unknown(text))?;
        Ok(Chord { modifiers, key })
    }
}

impl Chord {
    /// The key events of pressing and releasing the chord. `command` is the
    /// editing command the key itself carries out, for a platform whose keys
    /// do not do it by themselves.
    pub(crate) fn events(&self, command: Option<&str>) -> Result<Vec<DispatchKeyEventParams>> {
        let mut events = Vec::new();
        let mut held = 0;
        let mut down = Vec::new();
        for name in &self.modifiers {
            let (Some((_, bit)), Some(key)) = (modifier(name), Key::new(name, 0)) else {
                continue;
            };
            held |= bit;
            events.push(key.down(held, None)?);
            down.push((key, bit));
        }
        events.push(self.key.down(held, command)?);
        events.push(self.key.up(held)?);
        for (key, bit) in down.into_iter().rev() {
            held &= !bit;
            events.push(key.up(held)?);
        }
        Ok(events)
    }
}

/// The key that types `c`, if the keyboard has one.
pub(crate) fn typing(c: char) -> Option<Chord> {
    let key = match c {
        '\n' => Key::new("Enter", 0),
        '\t' => Key::new("Tab", 0),
        c => Key::new(c.encode_utf8(&mut [0; 4]), 0),
    }?;
    Some(Chord {
        modifiers: Vec::new(),
        key,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Each event as `kind key/text modifiers`.
    fn sent(chord: &str) -> Vec<String> {
        let chord: Chord = chord.parse().unwrap();
        chord
            .events(None)
            .unwrap()
            .iter()
            .map(|e| {
                format!(
                    "{} {}/{} {}",
                    e.r#type.as_ref(),
                    e.key.as_deref().unwrap_or_default(),
                    e.text.as_deref().unwrap_or_default().escape_default(),
                    e.modifiers.unwrap_or_default()
                )
            })
            .collect()
    }

    #[test]
    fn a_character_types_itself_and_a_named_key_does_not() {
        assert_eq!(sent("5"), ["keyDown 5/5 0", "keyUp 5/ 0"]);
        assert_eq!(sent("A"), ["keyDown A/A 0", "keyUp A/ 0"]);
        assert_eq!(sent("Space"), ["keyDown  /  0", "keyUp  / 0"]);
        assert_eq!(sent("+"), ["keyDown +/+ 0", "keyUp +/ 0"]);
        assert_eq!(sent("enter"), ["keyDown Enter/\\r 0", "keyUp Enter/ 0"]);
        assert_eq!(sent("Tab"), ["rawKeyDown Tab/ 0", "keyUp Tab/ 0"]);
    }

    #[test]
    fn a_chord_holds_its_modifiers_around_the_key() {
        assert_eq!(
            sent("Control+z"),
            [
                "rawKeyDown Control/ 2",
                "rawKeyDown z/ 2",
                "keyUp z/ 2",
                "keyUp Control/ 0"
            ]
        );
        assert_eq!(
            sent("ctrl+Shift+z")[2],
            "rawKeyDown Z/ 10",
            "Shift makes it a capital, and Control keeps it from being typed"
        );
        assert_eq!(sent("Shift+1")[1], "keyDown !/! 8");
        assert_eq!(sent("Shift+ArrowDown")[1], "rawKeyDown ArrowDown/ 8");
        assert_eq!(sent("Control++")[1], "rawKeyDown +/ 2");
        assert_eq!(sent("Ctrl"), ["rawKeyDown Control/ 0", "keyUp Control/ 0"]);
    }

    #[test]
    fn the_main_keyboards_key_is_pressed_where_the_number_pad_has_one_too() {
        assert_eq!(definition("-").unwrap().code, "Minus");
        assert_eq!(definition("Home").unwrap().code, "Home");
        assert_eq!(definition("ArrowDown").unwrap().code, "ArrowDown");
    }

    #[test]
    fn what_is_not_a_key_is_refused_with_what_is() {
        for bad in ["", "Hello", "Hyper+z", "Control+", "Control+nope"] {
            let parsed = bad.parse::<Chord>();
            // `Control+` is Control and the plus key.
            if bad == "Control+" {
                assert!(parsed.is_ok());
                continue;
            }
            let why = parsed.unwrap_err().to_string();
            assert!(why.contains("Control+z"), "{bad}: {why}");
        }
        assert!(typing('é').is_none());
        assert!(typing('\n').is_some());
    }
}
