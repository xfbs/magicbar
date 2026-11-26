//! magicbar firmware: draws a [`Scene`] on the Galactic Unicorn at 60 fps.
//!
//! For now it cycles through the built-in demos; MQTT comes next.
//!
//! Buttons:
//! - A: next demo
//! - B: scroll a test message
//! - BRIGHT+ / BRIGHT−: brightness (hold to ramp)

#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_rp::bind_interrupts;
use embassy_rp::peripherals::{PIO0, USB};
use embassy_rp::pio::{self, Pio};
use embassy_rp::usb::{self as rp_usb, Driver};
use embassy_time::{Duration, Instant, Ticker};
use galactic_unicorn::{AudioInterruptHandler, Button, GalacticUnicorn, HEIGHT, WIDTH};
use log::info;
use magicbar_scene::{Rgb888, demo};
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

/// Turns "is held" into "was just pressed".
#[derive(Default)]
struct Edge(bool);

impl Edge {
    fn pressed(&mut self, held: bool) -> bool {
        let pressed = held && !self.0;
        self.0 = held;
        pressed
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
    let mut demo_index = 0;
    let mut scene = demo::scene(demo_index);
    let (mut a, mut b) = (Edge::default(), Edge::default());
    info!("magicbar up, {WIDTH}x{HEIGHT}");

    let mut ticker = Ticker::every(Duration::from_hz(60));
    loop {
        if a.pressed(unicorn.is_pressed(Button::A)) {
            demo_index = (demo_index + 1) % demo::COUNT;
            scene = demo::scene(demo_index);
            info!("demo {demo_index}");
        }
        if b.pressed(unicorn.is_pressed(Button::B)) {
            scene.show_message("test message", Rgb888::new(255, 255, 0));
        }
        if unicorn.is_pressed(Button::BrightnessUp) {
            unicorn.adjust_brightness(0.01);
        }
        if unicorn.is_pressed(Button::BrightnessDown) {
            unicorn.adjust_brightness(-0.01);
        }

        let Ok(()) = scene.render(Instant::now().as_millis(), &mut graphics);
        unicorn.update(&graphics);
        ticker.next().await;
    }
}
