//! Windows, Linux, macOS and iOS: the game is a file next to the program.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use aether_core::asset::Pak;
use aether_platform::MappedFile;
use winit::event_loop::EventLoop;
use winit::window::Window;

use crate::player::{Player, Settings};

const HELP: &str = "\
Usage: aether_runtime [OPTIONS] [GAME]

  GAME                  Game to play (.aetherpak), if it is not next to this program
  --soak-test SECONDS   Play by itself for so long, measure and end
  --size WIDTHxHEIGHT   Size of the window in pixels
  --help                Show this help";

#[derive(Debug, Default, PartialEq)]
struct Options {
    game: Option<PathBuf>,
    settings: Settings,
}

/// Returns `None` if help was requested.
fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Option<Options>, String> {
    let mut options = Options::default();
    while let Some(argument) = arguments.next() {
        let (name, value) = match argument.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
            _ => (argument.as_str(), None),
        };
        let mut value = || {
            value
                .clone()
                .or_else(|| arguments.next())
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match name {
            "--help" | "-h" => return Ok(None),
            "--soak-test" => {
                let text = value()?;
                let seconds = text.parse().ok().filter(|s: &f32| s.is_finite() && *s > 0.0);
                options.settings.soak_test =
                    Some(seconds.ok_or_else(|| format!("Not a number of seconds: {text}"))?);
            }
            "--size" => {
                let text = value()?;
                let size = text.split_once('x').and_then(|(width, height)| {
                    let side = |s: &str| s.parse().ok().filter(|n| (1..=16384).contains(n));
                    Some([side(width)?, side(height)?])
                });
                options.settings.size = Some(size.ok_or_else(|| format!("Not a size: {text}"))?);
            }
            other if other.starts_with('-') => return Err(format!("Unknown option: {other}")),
            other => {
                if options.game.replace(other.into()).is_some() {
                    return Err("Only one game can be played".to_owned());
                }
            }
        }
    }
    Ok(Some(options))
}

/// Exported games are named like the program and lie next to it, or in the resources of a macOS
/// app.
fn find_game(program: &Path) -> Option<PathBuf> {
    let folder = program.parent()?;
    let extension = aether_core::asset::pak::EXTENSION;
    let own = program.with_extension(extension);
    let game = format!("game.{extension}");
    let places = [own, folder.join(&game), folder.join("../Resources").join(&game)];
    places.into_iter().find(|p| p.is_file())
}

fn play(options: Options) -> Result<(), String> {
    let game = match options.game {
        Some(game) => game,
        None => std::env::current_exe()
            .ok()
            .and_then(|program| find_game(&program))
            .ok_or("there is no game next to this program")?,
    };
    let broken = |e: &dyn std::fmt::Display| format!("{} cannot be opened: {e}", game.display());
    let pak =
        Pak::open(MappedFile::open(&game).map_err(|e| broken(&e))?).map_err(|e| broken(&e))?;
    let events = EventLoop::with_user_event().build().map_err(|e| e.to_string())?;
    let attributes =
        Window::default_attributes().with_inner_size(winit::dpi::LogicalSize::new(1280, 720));
    let mut player = Player::new(&pak, options.settings, attributes, events.create_proxy())?;
    drop(pak);
    events.run_app(&mut player).map_err(|e| e.to_string())?;
    player.failure.map_or(Ok(()), Err)
}

struct ErrorOutput;

impl log::Log for ErrorOutput {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn || metadata.target().starts_with("aether")
    }
    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            use std::io::Write;
            // Without a console there is nobody to tell.
            let _ = writeln!(std::io::stderr(), "{}: {}", record.level(), record.args());
        }
    }
    fn flush(&self) {}
}

pub fn main() -> ExitCode {
    if log::set_logger(&ErrorOutput).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    crate::report_panics();
    let options = match parse(std::env::args().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("{message}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    let is_test = options.settings.soak_test.is_some();
    match play(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("The game cannot be played: {reason}");
            if !is_test {
                show_error(&format!("The game cannot be played: {reason}"));
            }
            ExitCode::FAILURE
        }
    }
}

/// Released Windows programs have no console.
#[cfg(windows)]
fn show_error(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    if cfg!(debug_assertions) {
        return;
    }
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (message, title) = (wide(message), wide("Error"));
    // SAFETY: both texts end with a zero and live until the call returns.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), message.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR)
    };
}

#[cfg(not(windows))]
fn show_error(_: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_read() {
        let parse = |args: &[&str]| parse(args.iter().map(|s| s.to_string()));
        let settings = Settings { soak_test: Some(2.5), size: Some([800, 600]) };
        let expected = Options { game: Some("a.aetherpak".into()), settings };
        for args in [
            &["--soak-test", "2.5", "--size=800x600", "a.aetherpak"][..],
            &["a.aetherpak", "--size", "800x600", "--soak-test=2.5"],
        ] {
            assert_eq!(parse(args).unwrap().as_ref(), Some(&expected));
        }
        assert_eq!(parse(&["--help"]), Ok(None));
        for bad in [
            &["--nope"][..],
            &["--soak-test"],
            &["--soak-test", "0"],
            &["--soak-test", "NaN"],
            &["--size=800"],
            &["--size=0x5"],
            &["a", "b"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }
}
