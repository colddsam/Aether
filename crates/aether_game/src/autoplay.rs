//! Plays a game by itself, so that tests also run what needs a player.

/// Keys that games are likely to use. The first four walk in turns.
const WALK: [&str; 4] = ["w", "d", "s", "a"];
const ACTIONS: [&str; 3] = ["space", "e", "enter"];

/// The keys that are held in a tick, always the same for the same tick: it walks one way after
/// another, a bit further each time around, and tries an action about once per second.
pub fn keys(tick: u64) -> impl Iterator<Item = (&'static str, bool)> {
    let step = tick / 45;
    // Pauses now and then, since standing still can matter as well.
    let walking = (step % 9 != 8).then_some((step % 9 % 4) as usize);
    let action = (tick % 60 < 6).then_some((tick / 60) as usize % ACTIONS.len());
    let walk = WALK.into_iter().enumerate().map(move |(i, key)| (key, walking == Some(i)));
    walk.chain(ACTIONS.into_iter().enumerate().map(move |(i, key)| (key, action == Some(i))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_pressed_and_released() {
        for key in WALK.into_iter().chain(ACTIONS) {
            let held = |tick| keys(tick).any(|(k, down)| k == key && down);
            let count = (0..600).filter(|&t| held(t)).count();
            assert!((12..400).contains(&count), "{key}: {count}");
        }
    }
}
