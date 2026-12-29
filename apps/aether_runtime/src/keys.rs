//! Names of keys as scripts know them, the same as in the editor.

use winit::event::KeyEvent;
use winit::keyboard::{Key, PhysicalKey};

/// Letters and digits are what the keyboard's layout says; for the rest and for layouts without
/// Latin letters the place on the keyboard counts.
pub fn name(event: &KeyEvent) -> Option<String> {
    if let Key::Character(text) = &event.logical_key
        && let [letter] = text.as_bytes()
        && letter.is_ascii_alphanumeric()
    {
        return Some(text.to_ascii_lowercase());
    }
    let PhysicalKey::Code(code) = event.physical_key else { return None };
    Some(from_code(&format!("{code:?}")))
}

fn from_code(code: &str) -> String {
    let plain = ["Key", "Digit", "Arrow", "Numpad"]
        .into_iter()
        .find_map(|start| code.strip_prefix(start).filter(|rest| !rest.is_empty()))
        .unwrap_or(code);
    match plain {
        "ShiftLeft" | "ShiftRight" => "shift".to_owned(),
        "ControlLeft" | "ControlRight" => "ctrl".to_owned(),
        "AltLeft" | "AltRight" => "alt".to_owned(),
        other => other.to_ascii_lowercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::KeyCode;

    #[test]
    fn keys_have_the_names_that_scripts_use() {
        for (code, name) in [
            (KeyCode::KeyW, "w"),
            (KeyCode::Digit1, "1"),
            (KeyCode::ArrowUp, "up"),
            (KeyCode::Space, "space"),
            (KeyCode::Enter, "enter"),
            (KeyCode::NumpadEnter, "enter"),
            (KeyCode::ShiftRight, "shift"),
            (KeyCode::ControlLeft, "ctrl"),
            (KeyCode::PageUp, "pageup"),
            (KeyCode::Escape, "escape"),
        ] {
            assert_eq!(from_code(&format!("{code:?}")), name);
        }
    }
}
