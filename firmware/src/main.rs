//! magicbar firmware: draws a [`Scene`] on the Galactic Unicorn at 60 fps.
//!
//! Everything above the hardware lives in `magicbar_core`: this file reads the pins,
//! runs the app manager every frame, and copies its framebuffer to the display.
//!
//! - BRIGHT+ / BRIGHT−: brightness (hold to ramp)
//! - VOL+ / VOL−: volume (hold to ramp)
//! - SLEEP: for now, a test notification

#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_rp::bind_interrupts;
use embassy_rp::peripherals::{PIO0, USB};
use embassy_rp::pio::{self, Pio};
use embassy_rp::usb::{self as rp_usb, Driver};
use embassy_time::{Duration, Instant, Ticker};
use galactic_unicorn::pico_synth::Waveform;
use galactic_unicorn::{AudioInterruptHandler, GalacticUnicorn, HEIGHT, WIDTH};
use log::info;
use magicbar_core::app::Manager;
use magicbar_core::apps::{clock::Clock, life::Life, status::Status, timer::Timer};
use magicbar_core::input::{Button, Buttons, Press};
use magicbar_core::sound::{Play, Player};
use magicbar_core::{Framebuffer, Rgb888};
use panic_halt as _;
use pico_graphics::PenRgb888;

mod usb;

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => rp_usb::InterruptHandler<USB>;
    PIO0_IRQ_0 => pio::InterruptHandler<PIO0>;
    DMA_IRQ_0 => AudioInterruptHandler;
});

#[embassy_executor::task]
async fn usb_task(driver: Driver<'static, USB>) {
    usb::run(driver).await
}

/// Brightness change per press or repeat.
const BRIGHTNESS_STEP: f32 = 0.05;
/// Volume change per press or repeat.
const VOLUME_STEP: f32 = 0.05;

/// Start a note on the synth. It fades out by itself: no release needed.
fn play_note(unicorn: &mut GalacticUnicorn<'_>, play: Play) {
    unicorn.synth_channel(play.voice, |c| {
        c.waveforms = Waveform::SINE;
        c.frequency = play.note.freq_hz;
        c.attack_ms = 5;
        c.decay_ms = play.note.length_ms;
        c.sustain = 0;
        c.release_ms = 50;
        c.trigger_attack();
    });
    unicorn.play_synth();
}

/// When this firmware was built (ms since 1970), and the build machine's time zone.
const BUILD_UNIX_MS: &str = env!("MAGICBAR_BUILD_UNIX_MS");
const BUILD_UTC_OFFSET_MIN: &str = env!("MAGICBAR_BUILD_UTC_OFFSET_MIN");

/// Start the clock at the build time, until the CLI or server can set it.
///
/// Runs slow by however long flashing took, and is wrong after every later reboot
/// by however long the board has been unplugged.
fn set_clock_from_build_time<const N: usize>(manager: &mut Manager<'_, N>) {
    let (Ok(unix_ms), Ok(offset)) = (BUILD_UNIX_MS.parse::<i64>(), BUILD_UTC_OFFSET_MIN.parse::<i32>()) else {
        return;
    };
    let clock = manager.clock_mut();
    clock.set(Instant::now().as_millis(), unix_ms);
    clock.set_utc_offset_min(offset);
    info!("clock set to build time, UTC{offset:+} min");
}

/// The driver's name for `button`.
fn pin_for(button: Button) -> galactic_unicorn::Button {
    use galactic_unicorn::Button as Hw;
    match button {
        Button::A => Hw::A,
        Button::B => Hw::B,
        Button::C => Hw::C,
        Button::D => Hw::D,
        Button::Sleep => Hw::Sleep,
        Button::VolumeUp => Hw::VolumeUp,
        Button::VolumeDown => Hw::VolumeDown,
        Button::BrightnessUp => Hw::BrightnessUp,
        Button::BrightnessDown => Hw::BrightnessDown,
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    spawner.spawn(usb_task(Driver::new(p.USB, Irqs)).unwrap());

    let pio = Pio::new(p.PIO0, Irqs);
    let mut unicorn = GalacticUnicorn::new(galactic_unicorn::peripherals!(p, pio), Irqs);
    unicorn.set_brightness(0.5);
    unicorn.set_volume(0.5);

    let mut graphics = PenRgb888::<WIDTH, HEIGHT>::new();
    let mut buttons = Buttons::new();
    let mut fb = Framebuffer::new();
    let mut clock = Clock::new();
    let mut timer = Timer::new();
    let mut status = Status::new();
    // Not random, but it only seeds the screensaver.
    let mut life = Life::new(Instant::now().as_ticks() as u32);
    let mut manager = Manager::new([&mut clock, &mut timer, &mut status, &mut life], Instant::now().as_millis());
    set_clock_from_build_time(&mut manager);
    let mut player = Player::new();
    info!("magicbar up, {WIDTH}x{HEIGHT}");

    let mut ticker = Ticker::every(Duration::from_hz(60));
    loop {
        let now_ms = Instant::now().as_millis();
        let (mut brightness_step, mut volume_step) = (0.0, 0.0);
        let mut test_notification = false;
        buttons.poll(now_ms, |b| unicorn.is_pressed(pin_for(b)), |event| {
            info!("{:?} {:?}", event.button, event.press);
            match (event.button, event.press) {
                (Button::BrightnessUp, Press::Down | Press::Repeat) => brightness_step += BRIGHTNESS_STEP,
                (Button::BrightnessDown, Press::Down | Press::Repeat) => brightness_step -= BRIGHTNESS_STEP,
                (Button::VolumeUp, Press::Down | Press::Repeat) => volume_step += VOLUME_STEP,
                (Button::VolumeDown, Press::Down | Press::Repeat) => volume_step -= VOLUME_STEP,
                (Button::Sleep, Press::Short) => test_notification = true,
                _ => manager.handle(event, now_ms),
            }
        });
        if test_notification {
            manager.notify("test notification", Rgb888::new(255, 200, 0));
        }
        if brightness_step != 0.0 {
            unicorn.adjust_brightness(brightness_step);
        }
        if volume_step != 0.0 {
            unicorn.adjust_volume(volume_step);
        }

        manager.render(now_ms, &buttons, &mut fb);
        let Ok(()) = fb.draw_to(&mut graphics);
        unicorn.update(&graphics);

        if let Some(sound) = manager.take_sound() {
            info!("sound {sound:?}");
            player.start(sound, now_ms);
        }
        player.poll(now_ms, |play| play_note(&mut unicorn, play));
        ticker.next().await;
    }
}
