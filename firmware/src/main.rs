//! magicbar firmware: draws a [`Scene`] on the Galactic Unicorn at 60 fps.
//!
//! Everything above the hardware lives in `magicbar_core`: this file reads the pins,
//! runs the app manager every frame, and copies its framebuffer to the display.
//!
//! - BRIGHT+ / BRIGHT−: brightness (hold to ramp)
//! - SLEEP: for now, a test notification

#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_rp::bind_interrupts;
use embassy_rp::peripherals::{PIO0, USB};
use embassy_rp::pio::{self, Pio};
use embassy_rp::usb::{self as rp_usb, Driver};
use embassy_time::{Duration, Instant, Ticker};
use galactic_unicorn::{AudioInterruptHandler, GalacticUnicorn, HEIGHT, WIDTH};
use log::info;
use magicbar_core::app::Manager;
use magicbar_core::apps::{life::Life, status::Status};
use magicbar_core::input::{Button, Buttons, Press};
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

    let mut graphics = PenRgb888::<WIDTH, HEIGHT>::new();
    let mut buttons = Buttons::new();
    let mut fb = Framebuffer::new();
    let mut status = Status::new();
    // Not random, but it only seeds the screensaver.
    let mut life = Life::new(Instant::now().as_ticks() as u32);
    let mut manager = Manager::new([&mut status, &mut life], Instant::now().as_millis());
    info!("magicbar up, {WIDTH}x{HEIGHT}");

    let mut ticker = Ticker::every(Duration::from_hz(60));
    loop {
        let now_ms = Instant::now().as_millis();
        let mut brightness_step = 0.0;
        let mut test_notification = false;
        buttons.poll(now_ms, |b| unicorn.is_pressed(pin_for(b)), |event| {
            info!("{:?} {:?}", event.button, event.press);
            match (event.button, event.press) {
                (Button::BrightnessUp, Press::Down | Press::Repeat) => brightness_step += BRIGHTNESS_STEP,
                (Button::BrightnessDown, Press::Down | Press::Repeat) => brightness_step -= BRIGHTNESS_STEP,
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

        manager.render(now_ms, &buttons, &mut fb);
        let Ok(()) = fb.draw_to(&mut graphics);
        unicorn.update(&graphics);
        ticker.next().await;
    }
}
