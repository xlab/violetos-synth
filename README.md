# Synth for VioletOS

A touch synthesizer and looper that runs on the phone itself: chord pads, eight sounds, dials, a looper with layers, and a library for your
tracks. It needs no Mac and no network.

This is a port to Rust of the browser instrument in [`synth/`](synth/), with its own sound engine. The screen, the sounds and the
looper follow the original.

- On [VioletOS.dev](https://violetos.dev) it is on the Home screen.
- On another VioletOS phone, install `synth-aarch64.elf` from the [latest release](https://github.com/xlab/violetos-synth/releases/latest).

## Build

The app is in [`app/`](app/). With Rust and Zig (or clang) on macOS or Linux:

```sh
rustup target add aarch64-unknown-linux-musl --toolchain stable
app/build.sh          # app/dist/synth-aarch64.elf
```

`app/vendor` has a copy of VioletOS's library for apps.

## The original

[Leanderlorenzo/violetos-synth](https://github.com/Leanderlorenzo/violetos-synth) shows the browser instrument on the phone while a Mac
nearby runs it. That version is in [`violet/`](violet/) and [`synth/`](synth/).
