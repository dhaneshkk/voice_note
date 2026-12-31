# TinyASR

The library source of [TinyASR](https://github.com/dkaraush/tinyasr) by Telegram, unchanged,
from commit `c2e03f26442ab2e4b9e14c3919a85eede2f86d84` (29 December 2026). Apache License 2.0,
see `LICENSE`.

It is copied here because the repository also holds more than 1 GB of models, which Cargo
would download for every build, and because version 0.1.0 on crates.io is still under the GPL.

`Cargo.toml` has one addition at its end, which turns off a warning.

To update: replace `src`, `Cargo.toml` and `LICENSE`, and the commit here and in
`src/models.rs`.
