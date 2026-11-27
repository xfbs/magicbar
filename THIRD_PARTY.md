# Third-party components

## CYW43439 Wi-Fi firmware

`firmware/cyw43-firmware/` holds the firmware, CLM and NVRAM blobs for the Wi-Fi
chip, built into the magicbar firmware image. Taken from
[embassy](https://github.com/embassy-rs/embassy/tree/cyw43-v0.7.0/cyw43-firmware)
at tag `cyw43-v0.7.0`, which got them from
[georgerobotics/cyw43-driver](https://github.com/georgerobotics/cyw43-driver).

Licensed under the Infineon Permissive Binary License 1.0: see
[`firmware/cyw43-firmware/LICENSE-permissive-binary-license-1.0.txt`](firmware/cyw43-firmware/LICENSE-permissive-binary-license-1.0.txt).

## galactic-unicorn-oxide

The display, audio and button driver is
[galactic-unicorn-oxide](https://github.com/Velrok/galactic-unicorn-oxide) (MIT),
used as a dependency. `firmware/src/usb.rs`, `firmware/memory.x` and
`firmware/build.rs` started as copies of its files.
