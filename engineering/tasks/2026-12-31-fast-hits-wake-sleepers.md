# Fast bodies wake what they hit

- Date: 2026-12-31. Type: bug. Crate: `aether_physics`. Not committed.

## Request
A fast marble that hits sleeping dominoes neither wakes nor topples them. It should, even if the contact starts and ends within one physics tick. Bodies that nothing hits must keep sleeping.

## Root cause
`PhysicsWorld::tick` finds contacts as far ahead as bodies travel in a tick, but `wake_islands` ran only once, before the substeps, and joined only bodies whose gap was at most 5 mm at that moment. A marble at 20 m/s covers 33 cm per tick, so it was usually farther away. The contact was still solved, since the marble was awake, but `Bodies::step` gives sleeping bodies no inverse mass: the marble stopped or bounced as if at a wall, and the domino got no speed. By the next tick the impact was over.

Kinematic bodies had the same fault: a fast one moved into a sleeper without pushing it.

## Fix
`PhysicsWorld::wake_hit` runs before each substep. It wakes the whole island of a sleeper that a moving body will reach within that substep, using the same 5 mm as `wake_islands`. The solver then treats the hit like any other. Contacts, broadphase, thresholds for falling asleep, public behaviour of commands and file formats are unchanged.

## Tests (`crates/aether_physics/tests/simulation.rs`)
| Test | Before | After |
| --- | --- | --- |
| `a_fast_marble_hits_sleeping_dominoes_like_waking_ones`: same speeds after the hit as awake dominoes, for 16 combinations of distance, spacing and bounce; then all fall | FAIL (speed 0 instead of 1.47 m/s) | PASS |
| `a_fast_kinematic_body_wakes_what_it_hits` | FAIL (0 instead of 24 m/s) | PASS |
| `a_fast_marble_that_misses_lets_dominoes_sleep`: 5 cm beside them | PASS | PASS |

## Results (Windows 11, `x86_64-pc-windows-msvc`)
| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo check --locked --workspace`, and editor, cli, runtime alone | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --locked --workspace --no-fail-fast`, in two halves with `--exclude` | PASS: 506 passed, 0 failed, 15 ignored |
| `cargo clippy --locked --workspace --target wasm32-unknown-unknown -- -D warnings` | PASS |
| `cargo check --locked -p aether_physics` for Linux x64 and arm64, macOS arm64, Android arm64 | PASS, compile only |
| `aether test --profile linux-low-end-4gb --profile android-mid-arm64 --seconds 10` with a copy of `examples/coin_hunt.aether` | PASS: Linux (QEMU, software GPU) 13.4 FPS, Android (x86_64 emulator) 243.5 FPS. The game uses physics, but has no marble and dominoes |
| Browser at runtime | BLOCKED: the web profiles need a 377 MB download |
| macOS, iOS, Linux arm64, physical phones at runtime | BLOCKED: no device here |

## Performance and security
- `speed.rs`, release, three runs each before and after, taken in turns: 1000 boxes 6.6 to 7.0 ms per tick once settled, 1000 mixed shapes 12.2 to 13.9 ms, both before and after. The difference is within the variance.
- Ticks still allocate nothing (`ticks_do_not_allocate`). No `unsafe`, dependencies or new input.

## Known limits
- With 5 substeps or fewer (the default is 8), and rarely with more, sleepers that nearly touch each other (seen at a distance of 6 mm) can share the momentum of a hit slightly differently than awake ones. They do wake. Avoiding it would mean waking everything within 1 cm of a hit.
- As for awake bodies, contacts are searched once per tick, so a body that is hit can reach another one that was not near it only in the next tick.
