//! Keys that the player holds.

use std::collections::BTreeSet;

/// Keys are named in lower case, like `a`, `space`, `enter` or `up`.
#[derive(Clone, Debug, Default)]
pub struct Input {
    down: BTreeSet<String>,
    pressed: Vec<String>,
}

impl Input {
    pub fn set(&mut self, key: &str, is_down: bool) {
        let key = key.to_ascii_lowercase();
        if !is_down {
            self.down.remove(&key);
        } else if self.down.insert(key.clone()) {
            self.pressed.push(key);
        }
    }

    /// Lets go of everything, for example when the window loses the keyboard.
    pub fn clear(&mut self) {
        self.down.clear();
        self.pressed.clear();
    }

    pub fn is_down(&self, key: &str) -> bool {
        self.down.contains(key.to_ascii_lowercase().as_str())
    }

    /// From -1 to 1.
    pub fn axis(&self, name: &str) -> Option<f32> {
        let (less, more) = match name {
            "horizontal" => (["a", "left"], ["d", "right"]),
            "vertical" => (["s", "down"], ["w", "up"]),
            _ => return None,
        };
        let held = |keys: [&str; 2]| f32::from(u8::from(keys.iter().any(|k| self.is_down(k))));
        Some(held(more) - held(less))
    }

    /// Keys that went down since the last call.
    pub(crate) fn take_pressed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pressed)
    }
}
