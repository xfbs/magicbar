//! magicbar in the browser: connect to a board on USB, see what it is, and flash
//! the firmware this page carries.
//!
//! Flashing takes two picks in the browser's device list: the board as it runs
//! magicbar (to restart it into boot mode), then the board in boot mode ("RP2350
//! Boot"), which to the browser is another device. A new board (BOOTSEL held while
//! plugging in) only needs the second.

mod boot;
mod usb;

use std::cell::RefCell;
use std::rc::Rc;

use gloo_timers::future::TimeoutFuture;
use magicbar_flash::Image;
use magicbar_flash::write::{self, Step};
use magicbar_protocol::{Info, Request, Response, fingerprint};
use yew::prelude::*;

/// The firmware this page writes (built in by `build.rs`).
static FIRMWARE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/firmware.bin"));
/// What it was built from.
const FIRMWARE_COMMIT: &str = env!("MAGICBAR_FIRMWARE_COMMIT");
const FIRMWARE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Where things are.
#[derive(Clone, PartialEq)]
enum State {
    /// Nothing connected yet.
    Idle,
    Connecting,
    Connected(Info),
    /// The board is restarting into boot mode, to be picked again.
    Restarting,
    /// Waiting for the person to pick the boot ROM. `new`: a board that doesn't run
    /// magicbar yet (so: how to get it into boot mode).
    ChooseBootRom {
        new: bool,
    },
    Flashing(Step),
    /// Written: waiting for the board to start again.
    Starting,
    Flashed(Info),
    Failed(String),
}

type Slot = Rc<RefCell<Option<usb::Board>>>;

#[function_component]
fn App() -> Html {
    let state = use_state(|| State::Idle);
    let board: Slot = use_mut_ref(|| None);

    if !web_usb_supported() {
        return html! {
            <main>
                <h1>{ "magicbar" }</h1>
                <p class="note">{ "This browser can't talk to USB devices. Use Chrome or Edge." }</p>
            </main>
        };
    }

    let connect = {
        let (state, board) = (state.clone(), board.clone());
        Callback::from(move |_| {
            let (state, board) = (state.clone(), board.clone());
            state.set(State::Connecting);
            wasm_bindgen_futures::spawn_local(async move {
                state.set(match usb::Board::choose().await {
                    Ok(Some(chosen)) => match info_of(chosen, &board).await {
                        Ok(info) => State::Connected(info),
                        Err(why) => State::Failed(why),
                    },
                    Ok(None) => State::Idle,
                    Err(why) => State::Failed(why),
                });
            });
        })
    };

    let flash = {
        let (state, board) = (state.clone(), board.clone());
        Callback::from(move |_| {
            let Some(connected) = board.borrow_mut().take() else { return };
            let state = state.clone();
            state.set(State::Restarting);
            wasm_bindgen_futures::spawn_local(async move {
                match connected.restart_into_boot_mode().await {
                    Ok(()) => {
                        // A moment for it to restart and show up as the boot ROM.
                        TimeoutFuture::new(1500).await;
                        state.set(State::ChooseBootRom { new: false });
                    }
                    Err(why) => state.set(State::Failed(why)),
                }
            });
        })
    };

    let new_board = {
        let state = state.clone();
        Callback::from(move |e: MouseEvent| {
            e.prevent_default();
            state.set(State::ChooseBootRom { new: true });
        })
    };

    let choose_boot_rom = {
        let (state, board) = (state.clone(), board.clone());
        Callback::from(move |_| {
            let (state, board) = (state.clone(), board.clone());
            wasm_bindgen_futures::spawn_local(async move {
                match flash_boot_rom(&state, &board).await {
                    Ok(Some(info)) => state.set(State::Flashed(info)),
                    Ok(None) => {} // picked nothing: stay
                    Err(why) => state.set(State::Failed(why)),
                }
            });
        })
    };

    let connecting = *state == State::Connecting;
    html! {
        <main>
            <h1>{ "magicbar" }</h1>
            <p class="note">
                { format!("This page carries firmware {FIRMWARE_VERSION} ({FIRMWARE_COMMIT}).") }
            </p>
            { match &*state {
                State::Idle | State::Failed(_) | State::Connecting => html! {
                    <>
                        <button onclick={connect} disabled={connecting}>{ "Connect a board" }</button>
                        <p class="note">
                            { "Plug the board in with USB, then connect. " }
                            <a href="#" onclick={new_board}>{ "My board doesn't run magicbar yet" }</a>
                        </p>
                    </>
                },
                State::Connected(info) | State::Flashed(info) => html! {
                    <>
                        if matches!(*state, State::Flashed(_)) {
                            <p class="done">{ "Flashed. The board is running again." }</p>
                        }
                        { details(info) }
                        <button onclick={flash}>{ "Flash firmware" }</button>
                        <p class="note">{ "Settings stay as they are." }</p>
                    </>
                },
                State::Restarting => html! {
                    <p class="note">{ "Restarting the board into boot mode…" }</p>
                },
                State::ChooseBootRom { new } => html! {
                    <>
                        if *new {
                            <p>
                                { "Unplug the board. Hold its " } <strong>{ "BOOTSEL" }</strong>
                                { " button (on the Pico, at the back) while you plug it in again, then let go." }
                            </p>
                        } else {
                            <p>
                                { "The board is in boot mode now. To the browser that's another device, so it asks once more." }
                            </p>
                        }
                        <button onclick={choose_boot_rom}>{ "Choose “RP2350 Boot”" }</button>
                    </>
                },
                State::Flashing(step) => progress(*step),
                State::Starting => html! {
                    <p class="note">{ "Written. Waiting for the board to start…" }</p>
                },
            } }
            if let State::Failed(why) = &*state {
                <p class="error">{ why }</p>
            }
        </main>
    }
}

/// Ask a board what it is, and keep it connected.
async fn info_of(mut connected: usb::Board, board: &Slot) -> Result<Info, String> {
    match connected.request(&Request::Info).await? {
        Response::Info(info) => {
            *board.borrow_mut() = Some(connected);
            Ok(info)
        }
        other => Err(format!("unexpected answer: {other:?}")),
    }
}

/// Pick the boot ROM, write the firmware, restart, and wait for the board to be
/// back. `None` if no device was picked.
async fn flash_boot_rom(
    state: &UseStateHandle<State>,
    board: &Slot,
) -> Result<Option<Info>, String> {
    let picked = nusb::request_device(&[boot::selector()]).await.map_err(|e| e.to_string())?;
    let Some(info) = picked else { return Ok(None) };
    let image = Image::from_embedded(FIRMWARE).ok_or("this page has no firmware built in")?;

    let mut picoboot =
        picoboot::Picoboot::new(boot::BootRom::new(info)).map_err(|e| e.to_string())?;
    let conn = write::prepare(&mut picoboot).await.map_err(|e| e.to_string())?;
    write::write(conn, &image, |step| state.set(State::Flashing(step)))
        .await
        .map_err(|e| e.to_string())?;
    write::restart(conn).await.map_err(|e| e.to_string())?;
    drop(picoboot);

    // The browser remembers the board as it runs magicbar: find it again, no picker.
    state.set(State::Starting);
    for _ in 0..40 {
        TimeoutFuture::new(500).await;
        if let Ok(Some(found)) = usb::Board::find().await {
            return info_of(found, board).await.map(Some);
        }
    }
    Err("The board didn't come back by itself. Connect it again: it runs magicbar now.".into())
}

fn progress(step: Step) -> Html {
    let (what, done, total) = match step {
        Step::Erasing => ("Erasing…", 0, 1),
        Step::Writing(done, total) => ("Writing…", done, total),
        Step::Checking(done, total) => ("Checking…", done, total),
    };
    html! {
        <>
            <p class="note">{ what }</p>
            <progress value={done.to_string()} max={total.to_string()} />
        </>
    }
}

fn details(info: &Info) -> Html {
    html! {
        <dl>
            <dt>{ "Firmware" }</dt>
            <dd>{ format!("{} ({})", info.firmware, info.commit) }</dd>
            <dt>{ "Protocol" }</dt>
            <dd>{ info.protocol }</dd>
            <dt>{ "Key" }</dt>
            <dd><code>{ fingerprint(&info.device_key).as_str() }</code></dd>
            <dt>{ "Running for" }</dt>
            <dd>{ uptime(info.uptime_ms) }</dd>
            <dt>{ "Time zone" }</dt>
            <dd>{ if info.zone.is_empty() { "UTC" } else { info.zone.as_str() } }</dd>
        </dl>
    }
}

fn uptime(ms: u64) -> String {
    let s = ms / 1000;
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

/// Whether the browser has WebUSB (`navigator.usb`): Chrome and Edge do.
fn web_usb_supported() -> bool {
    use js_sys::Reflect;
    use wasm_bindgen::JsValue;
    let navigator = Reflect::get(&js_sys::global(), &JsValue::from_str("navigator"));
    navigator.is_ok_and(|n| Reflect::has(&n, &JsValue::from_str("usb")).unwrap_or(false))
}

fn main() {
    yew::Renderer::<App>::new().render();
}
