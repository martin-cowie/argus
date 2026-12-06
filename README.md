<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/Logo-dark.svg">
    <img src="assets/Logo.svg" alt="Argus" width="320">
  </picture>
</h1>

[![CI](https://github.com/martin-cowie/argus/actions/workflows/ci.yml/badge.svg)](https://github.com/martin-cowie/argus/actions/workflows/ci.yml)

A desktop app for monitoring remote hosts over SSH, written in Rust with [gpui-kit](https://crates.io/crates/gpui-kit).

<img src="argus-screenshot.png" alt="Argus monitoring the load averages of three hosts" width="600">

Requires Rust 1.100 and the OpenSSH client (`ssh`). It runs on macOS and Linux; on Linux,
building needs the xkbcommon, Wayland, Vulkan and fontconfig development packages:

```sh
sudo apt-get install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan1 libfontconfig1-dev
```

Hosts are kept in `hosts.json` in the platform's data directory
(`~/Library/Application Support/Argus` on macOS, `~/.local/share/Argus` on Linux), and
passwords in the system keychain (the Secret Service on Linux).

```sh
make build   # build
make test    # run the tests
make run     # launch the app
make lint    # rustfmt and clippy
make app     # package dist/Argus.app (macOS)
```
