//! magicbar firmware: draws a [`Scene`] on the Galactic Unicorn at 60 fps.
//!
//! Everything above the hardware lives in `magicbar_core`: this file reads the pins,
//! runs the app manager every frame, and copies its framebuffer to the display.
//!
//! Every button goes to the manager, side buttons included; this file applies the
//! brightness and volume it asks for.

#![no_std]
#![no_main]

use core::ops::Range;

use embassy_embedded_hal::adapter::BlockingAsync;
use embassy_executor::Spawner;
use embassy_rp::bind_interrupts;
use embassy_rp::dma;
use embassy_rp::flash::{Blocking, Flash};
use embassy_rp::peripherals::{DMA_CH3, PIO0, PIO1, TRNG, USB};
use embassy_rp::pio::{self, Pio};
use embassy_rp::trng::{self, Trng};
use embassy_rp::usb::{self as rp_usb, Driver};
use embassy_time::{Duration, Instant, Ticker};
use galactic_unicorn::pico_synth::{AdsrPhase, Waveform};
use galactic_unicorn::{AudioInterruptHandler, GalacticUnicorn, HEIGHT, WIDTH};
use log::{info, warn};
use magicbar_core::Rgb888;
use magicbar_core::app::Manager;
use magicbar_core::apps::{
    alarm::Alarm, clock::Clock, life::Life, network::Network, pomodoro::Pomodoro, status::Status,
    timer::Timer,
};
use magicbar_core::identity::{self, PublicKey};
use magicbar_core::input::{Button, Buttons};
use magicbar_core::menu::SystemAction;
use magicbar_core::net::ServerConfig;
use magicbar_core::net::ServerState;
use magicbar_core::net::{Credentials, Password, Ssid, TrialCheck, WifiChange, WifiTrial};
use magicbar_core::persist::{
    CODE_KEY, DEVICE_KEY, SERVER_KEY, Saver, Store, Stored, TIME_KEY, WIFI_KEY, ZONE_KEY,
};
use magicbar_core::zone::{TimeZone, ZoneText};

use crate::config::After;
use magicbar_core::Framebuffer;
use magicbar_core::sound::{Play, Player};
use pico_graphics::PenRgb888;

mod config;
mod logbuf;
mod ntp;
mod rng;
mod server;
mod usb;
mod wifi;

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => rp_usb::InterruptHandler<USB>;
    PIO0_IRQ_0 => pio::InterruptHandler<PIO0>;
    PIO1_IRQ_0 => pio::InterruptHandler<PIO1>;
    TRNG_IRQ => trng::InterruptHandler<TRNG>;
    // Shared: the audio driver and the Wi-Fi chip's DMA each handle only their own channel.
    DMA_IRQ_0 => AudioInterruptHandler, dma::InterruptHandler<DMA_CH3>;
});

#[embassy_executor::task]
async fn usb_task(driver: Driver<'static, USB>) {
    usb::run(driver).await
}

/// Switch off voices that have faded out.
///
/// Notes fade to a sustain level of 0, but the synth's envelope moves in integer steps
/// that stop a little above it (by the division's remainder): up to -61 dB for the
/// chime's long second note. That would hum on forever as a faint high whine, so a
/// voice that has reached its (zero) sustain is turned off.
fn silence_finished_notes(unicorn: &mut GalacticUnicorn<'_>) {
    unicorn.with_synth(|synth| {
        for voice in synth.channels.iter_mut() {
            if voice.adsr_phase == AdsrPhase::Sustain && voice.sustain == 0 {
                voice.off();
            }
        }
    });
}

/// Start a note on the synth. It fades out by itself (see `silence_finished_notes`).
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

/// A panic: log it (the log survives the restart, see `logbuf`), then start over. A
/// frozen board helps nobody, and `magicbar logs` shows the message afterwards.
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    log::error!("PANIC: {info}");
    cortex_m::peripheral::SCB::sys_reset()
}

/// Flash this firmware uses: the first 2 MiB, which every Pico 2 W has.
const FLASH_SIZE: usize = 2 * 1024 * 1024;
/// Where settings are kept: the last 64 KiB of that, left out of the program area in
/// `memory.x`.
const STORAGE: Range<u32> = (FLASH_SIZE - 64 * 1024) as u32..FLASH_SIZE as u32;

/// When this firmware was built (ms since 1970), and the build machine's time zone:
/// its TZ string (with daylight saving) if `build.rs` found one, and its offset then.
const BUILD_UNIX_MS: &str = env!("MAGICBAR_BUILD_UNIX_MS");
const BUILD_TZ: &str = env!("MAGICBAR_BUILD_TZ");
const BUILD_UTC_OFFSET_MIN: &str = env!("MAGICBAR_BUILD_UTC_OFFSET_MIN");

/// Start the clock at the build time, until the CLI or server can set it.
///
/// Runs slow by however long flashing took, and is wrong after every later reboot
/// by however long the board has been unplugged.
fn set_clock_from_build_time<const N: usize>(manager: &mut Manager<'_, N>) {
    let Ok(unix_ms) = BUILD_UNIX_MS.parse::<i64>() else {
        return;
    };
    let clock = manager.clock_mut();
    clock.set(Instant::now().as_millis(), unix_ms);
    match TimeZone::parse(BUILD_TZ) {
        Ok(zone) => clock.set_zone(zone),
        Err(_) => clock.set_utc_offset_min(BUILD_UTC_OFFSET_MIN.parse().unwrap_or(0)),
    }
    info!("clock set to build time, zone {:?}", clock.zone().text());
}

/// How long after answering a Wi-Fi change the board switches networks.
const WIFI_SWITCH_DELAY_MS: u64 = 1000;

/// Save the Wi-Fi network to flash (an empty name: none).
async fn save_wifi<F>(store: &mut Store<F>, creds: &Credentials)
where
    F: embedded_storage_async::nor_flash::NorFlash,
{
    if let Err(e) = store.save(WIFI_KEY, Stored::Wifi(creds.clone())).await {
        info!("saving the wifi network failed: {e:?}");
    }
}

/// The device's secret key: loaded from flash, or made from the hardware random
/// number generator on first boot and saved.
///
/// If flash can't be read, a new key is made: the old one was lost anyway.
async fn load_or_make_device_key<F>(
    store: &mut Store<F>,
    trng: &mut Trng<'static, TRNG>,
) -> [u8; 32]
where
    F: embedded_storage_async::nor_flash::NorFlash,
{
    match store.get(DEVICE_KEY).await {
        Ok(Some(Stored::SecretKey(secret))) => secret,
        other => {
            if let Err(e) = other {
                info!("reading the device key failed ({e:?}); making a new one");
            }
            let mut secret = [0u8; 32];
            trng.fill_bytes(&mut secret).await;
            if let Err(e) = store.save(DEVICE_KEY, Stored::SecretKey(secret)).await {
                info!("saving the new device key failed: {e:?}");
            }
            info!("made a new device key");
            secret
        }
    }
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
    logbuf::init();
    let p = embassy_rp::init(Default::default());
    spawner.spawn(usb_task(Driver::new(p.USB, Irqs)).unwrap());

    // Blocking flash: writes stall the CPU for a few ms either way, and it needs no
    // DMA channel or interrupt. The display keeps refreshing (DMA from RAM).
    let flash = Flash::<_, Blocking, FLASH_SIZE>::new_blocking(p.FLASH);
    let mut store = Store::new(BlockingAsync::new(flash), STORAGE);

    spawner.spawn(
        wifi::wifi_task(
            spawner,
            wifi::Peripherals {
                pwr: p.PIN_23,
                dio: p.PIN_24,
                cs: p.PIN_25,
                clk: p.PIN_29,
                pio: p.PIO1,
                dma: p.DMA_CH3,
            },
        )
        .unwrap(),
    );

    let pio = Pio::new(p.PIO0, Irqs);
    let mut unicorn = GalacticUnicorn::new(galactic_unicorn::peripherals!(p, pio), Irqs);

    let mut graphics = PenRgb888::<WIDTH, HEIGHT>::new();
    let mut buttons = Buttons::new();
    let mut fb = Framebuffer::new();
    let mut clock = Clock::new();
    let mut alarm = Alarm::new();
    let mut timer = Timer::new();
    let mut pomodoro = Pomodoro::new();
    let mut status = Status::new();
    let mut network = Network::new();
    // Not random, but it only seeds the screensaver.
    let mut life = Life::new(Instant::now().as_ticks() as u32);
    let mut manager = Manager::new(
        [&mut clock, &mut alarm, &mut timer, &mut pomodoro, &mut status, &mut network, &mut life],
        Instant::now().as_millis(),
    );
    set_clock_from_build_time(&mut manager);
    let loaded = store.load(&mut manager, Instant::now().as_millis()).await;
    info!("settings loaded: {loaded:?}");
    let mut trng = Trng::new(p.TRNG, Irqs, trng::Config::default());
    let device_secret = load_or_make_device_key(&mut store, &mut trng).await;
    let device_key: PublicKey = identity::public_key(&device_secret);
    info!("device key {}", magicbar_protocol::fingerprint(&device_key));
    let mut seed = [0u8; 32];
    trng.fill_bytes(&mut seed).await;
    rng::seed(seed);

    if let Ok(Some(Stored::Code(code))) = store.get(CODE_KEY).await {
        server::set_code(code);
    }
    if let Ok(Some(Stored::Server(config))) = store.get(SERVER_KEY).await
        && !config.address.is_empty()
    {
        info!("server: {}", config.address.as_str());
        let _ = server::COMMANDS.try_send(server::Command::Configure(Some(config)));
    }
    let _ = server::SECRET.init(device_secret);
    // The saved network, and a new one on trial (kept only once it works).
    let mut saved_wifi: Option<Credentials> = None;
    let mut wifi_trial: Option<WifiTrial> = None;
    // A change of network waiting to happen, and when: a moment after the answer, so
    // an answer going out through the server isn't cut off by leaving the network.
    let mut wifi_switch: Option<(wifi::Command, u64)> = None;
    match store.get(WIFI_KEY).await {
        Ok(Some(Stored::Wifi(creds))) if !creds.ssid.is_empty() => {
            info!("wifi network: {:?}", creds.ssid.as_str());
            saved_wifi = Some(creds.clone());
            let _ = wifi::COMMANDS.try_send(wifi::Command::Connect(creds));
        }
        _ => info!("no wifi network set (magicbar wifi set …)"),
    }
    let mut saver = Saver::new(manager.snapshot());
    // A restart asked for over USB, and when to do it (after the response is out).
    let mut restart: Option<(After, u64)> = None;
    let mut player = Player::new();
    info!("magicbar up, {WIDTH}x{HEIGHT}");

    let mut ticker = Ticker::every(Duration::from_hz(60));
    loop {
        let now_ms = Instant::now().as_millis();
        buttons.poll(
            now_ms,
            |b| unicorn.is_pressed(pin_for(b)),
            |event| {
                info!("{:?} {:?}", event.button, event.press);
                manager.handle(event, now_ms);
            },
        );

        // Brightness applies to pixels written after it is set, so before `update`.
        unicorn.set_brightness(manager.brightness());
        unicorn.set_volume(manager.volume());
        let mut save_time_now = false;
        manager.set_wifi(wifi::status());
        manager.set_server(server::status());
        // A new network on trial: keep it once it works, else go back.
        if let Some(trial) = &mut wifi_trial {
            match trial.check(now_ms, &wifi::status(), &server::status().state) {
                TrialCheck::Waiting => {}
                TrialCheck::Works => {
                    info!("wifi {:?} works: saved", trial.new.ssid.as_str());
                    save_wifi(&mut store, &trial.new).await;
                    wifi::set_change(WifiChange::Kept(trial.new.ssid.clone()));
                    saved_wifi = Some(trial.new.clone());
                    wifi_trial = None;
                }
                TrialCheck::Failed(reason) => {
                    warn!(
                        "wifi {:?} didn't work ({}): back to {:?}",
                        trial.new.ssid.as_str(),
                        reason.as_str(),
                        trial.old.ssid.as_str()
                    );
                    wifi::set_change(WifiChange::Rejected { ssid: trial.new.ssid.clone(), reason });
                    manager.notify("NEW WIFI FAILED", Rgb888::new(255, 60, 40));
                    let _ = wifi::COMMANDS.try_send(wifi::Command::Connect(trial.old.clone()));
                    wifi_trial = None;
                }
            }
        }
        // From the server: a new login code (keep it), or a login to ask about.
        if let Ok(event) = server::EVENTS.try_receive() {
            match event {
                server::Event::Code(code) => {
                    if let Err(e) = store.save(CODE_KEY, Stored::Code(code)).await {
                        info!("saving the login code failed: {e:?}");
                    }
                }
                server::Event::ConfirmLogin { id, name } => manager.ask_login(id, &name, now_ms),
            }
        }
        // To the server: answers, and actions from the menu.
        if let Some((id, accepted)) = manager.take_login_answer() {
            info!("login {}", if accepted { "accepted" } else { "declined" });
            let _ = server::COMMANDS.try_send(server::Command::LoginAnswer { id, accepted });
        }
        if let Some(action) = manager.take_action() {
            // Both need the server: say so rather than pretend.
            let (command, done) = match action {
                SystemAction::LogoutAll => (server::Command::LogoutAll, "EVERYONE LOGGED OUT"),
                SystemAction::NewCode => (server::Command::NewCode, "NEW LOGIN CODE"),
            };
            let connected = server::status().state == ServerState::Connected;
            if connected && server::COMMANDS.try_send(command).is_ok() {
                manager.notify(done, Rgb888::new(255, 255, 255));
            } else {
                manager.notify("NO SERVER", Rgb888::new(255, 60, 40));
            }
        }
        ntp::ENABLED.store(manager.ntp_enabled(), core::sync::atomic::Ordering::Relaxed);
        if let Some(synced) = ntp::SYNCED.try_take()
            && manager.ntp_enabled()
        {
            manager.clock_mut().set(synced.at_ms, synced.unix_ms);
            save_time_now = true;
        }
        manager.render(now_ms, &buttons, &mut fb);
        let Ok(()) = fb.draw_to(&mut graphics);
        unicorn.update(&graphics);

        if let Some(sound) = manager.take_sound() {
            info!("sound {sound:?}");
            player.start(sound, now_ms);
        }
        player.poll(now_ms, |play| play_note(&mut unicorn, play));
        silence_finished_notes(&mut unicorn);

        // A request from the CLI: answer it between frames.
        if let Ok((source, request)) = config::REQUESTS.try_receive() {
            let is_secret = matches!(request, magicbar_protocol::Request::WifiSet { .. });
            // Not log reads (they'd log themselves forever), and never a password.
            if is_secret {
                info!("request WifiSet (password not logged)");
            } else if !matches!(
                request,
                magicbar_protocol::Request::Log { .. }
                    | magicbar_protocol::Request::WifiScanResult(_)
            ) {
                info!("request {request:?}");
            }
            let (response, after) = if source == config::Source::Server && request.usb_only() {
                // Changing the server or logins takes someone at the device.
                (
                    magicbar_protocol::Response::Error(magicbar_protocol::Error::BadRequest),
                    After::Nothing,
                )
            } else {
                config::handle(request, &mut manager, now_ms, &device_key)
            };
            match source {
                config::Source::Usb => config::RESPONSES.send(response).await,
                config::Source::Server => config::NET_RESPONSES.send(response).await,
            }
            match after {
                After::Nothing => {}
                After::Server(config) => {
                    let saved = config
                        .clone()
                        .unwrap_or(ServerConfig { address: Default::default(), key: [0; 32] });
                    if let Err(e) = store.save(SERVER_KEY, Stored::Server(saved)).await {
                        info!("saving the server failed: {e:?}");
                    }
                    server::COMMANDS.send(server::Command::Configure(config)).await;
                }
                After::AddLogin(cli_key, name) => {
                    server::COMMANDS.send(server::Command::AddLogin { cli_key, name }).await;
                }
                After::Wifi(Some(creds)) => {
                    // Go back to what worked before, not to a network still on trial.
                    let old = wifi_trial.take().map(|t| t.old).or(saved_wifi.clone());
                    match old {
                        Some(old) if old != creds => {
                            info!(
                                "trying wifi {:?}; {:?} kept until it works",
                                creds.ssid.as_str(),
                                old.ssid.as_str()
                            );
                            let server_up = server::status().state == ServerState::Connected;
                            wifi::set_change(WifiChange::Trying(creds.ssid.clone()));
                            let starts = now_ms + WIFI_SWITCH_DELAY_MS;
                            wifi_trial =
                                Some(WifiTrial::new(creds.clone(), old, starts, server_up));
                        }
                        // The first network (nothing to go back to), or the same again.
                        _ => {
                            save_wifi(&mut store, &creds).await;
                            saved_wifi = Some(creds.clone());
                            wifi::set_change(WifiChange::None);
                        }
                    }
                    wifi_switch =
                        Some((wifi::Command::Connect(creds), now_ms + WIFI_SWITCH_DELAY_MS));
                }
                After::Wifi(None) => {
                    wifi_trial = None;
                    saved_wifi = None;
                    wifi::set_change(WifiChange::None);
                    save_wifi(
                        &mut store,
                        &Credentials { ssid: Ssid::new(), password: Password::new() },
                    )
                    .await;
                    wifi_switch = Some((wifi::Command::Forget, now_ms + WIFI_SWITCH_DELAY_MS));
                }
                After::SaveTime => save_time_now = true,
                After::Reboot => restart = Some((After::Reboot, now_ms + 200)),
                After::Bootsel => restart = Some((After::Bootsel, now_ms + 200)),
            }
        }
        if let Some((_, at)) = &wifi_switch
            && now_ms >= *at
            && let Some((command, _)) = wifi_switch.take()
        {
            wifi::COMMANDS.send(command).await;
        }
        if let Some((kind, at)) = &restart
            && now_ms >= *at
        {
            for (key, value) in saver.flush(&manager.snapshot()) {
                let _ = store.save(key, Stored::Setting(value)).await;
            }
            if let Some(unix_ms) = manager.clock().unix_ms(now_ms) {
                let _ = store.save(TIME_KEY, Stored::UnixMs(unix_ms)).await;
            }
            if saver.zone_due(manager.clock().zone())
                && let Ok(text) = ZoneText::try_from(manager.clock().zone().text())
            {
                let _ = store.save(ZONE_KEY, Stored::Zone(text)).await;
            }
            match kind {
                After::Bootsel => embassy_rp::rom_data::reset_to_usb_boot(0, 0),
                _ => cortex_m::peripheral::SCB::sys_reset(),
            }
        }

        // Save what changed (once it has settled), and the time every minute.
        for (key, value) in saver.due(now_ms, &manager.snapshot()) {
            if let Err(e) = store.save(key, Stored::Setting(value)).await {
                info!("saving setting {key:#x} failed: {e:?}");
            }
        }
        if saver.zone_due(manager.clock().zone())
            && let Ok(text) = ZoneText::try_from(manager.clock().zone().text())
            && let Err(e) = store.save(ZONE_KEY, Stored::Zone(text)).await
        {
            info!("saving the time zone failed: {e:?}");
        }
        if (saver.time_due(now_ms) || save_time_now)
            && let Some(unix_ms) = manager.clock().unix_ms(now_ms)
            && let Err(e) = store.save(TIME_KEY, Stored::UnixMs(unix_ms)).await
        {
            info!("saving the time failed: {e:?}");
        }
        ticker.next().await;
    }
}
