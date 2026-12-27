# cgs

[![Crates.io](https://img.shields.io/crates/v/cgs.svg)](https://crates.io/crates/cgs)
[![Tests](https://github.com/acsandmann/cgs/actions/workflows/test.yml/badge.svg?branch=main)](https://github.com/acsandmann/cgs/actions/workflows/test.yml)
[![Documentation](https://docs.rs/cgs/badge.svg)](https://docs.rs/cgs)

CGS provides native macOS windows, Core Animation layers, AppKit widgets and
ScreenCaptureKit previews. [API documentation](https://docs.rs/cgs).

## Choosing features

CGS enables no features by default. For a border drawn into a SkyLight window,
start with the window API alone.

```toml
[dependencies]
cgs = { version = "0.6", features = ["window-server"] }
```

| Feature | Module | What it adds |
| --- | --- | --- |
| `window-server` | `cgs::compositor` | `CgsWindow`, drawing contexts and the SkyLight connection. Uses Core Foundation and Core Graphics. |
| `layers` | `cgs::layers` | Core Animation transactions, backdrop blur and layer cleanup. |
| `compositor` | `cgs::compositor` | Combines `window-server` and `layers` with layer-backed windows, surfaces and window transactions. |
| `ui` | `cgs::ui` | AppKit widgets, settings, menus and windows. Includes `layers`. |
| `cover` | `cgs::screencapture::cover` | Screenshot-backed covers. Includes `compositor` and ScreenCaptureKit without Metal. |
| `screencapture` | `cgs::screencapture::preview` | Live capture, desktop snapshots, IOSurface layers and Metal rendering. Includes `compositor`. |
| `switcher` | `cgs::switcher` | Live window switcher with `screencapture` and a subset of AppKit for icons and fonts. |
| `updates` | `cgs::updates` | Updates an app from GitHub releases through Homebrew, on request or automatically. Adds `cgs::ui::updates` with `ui`. Includes `service`. |
| `service` | `cgs::service` | Installs and controls a launchd service for the current user. |
| `tracing` | | Window release diagnostics. Included by `ui`, `screencapture` and `updates`. |

For layer-backed borders, enable `compositor`. Both window features keep AppKit,
ScreenCaptureKit and Metal out of the dependency tree.

### Migrating from 0.5

Move widget imports under `cgs::ui`, including `cgs::ui::Ui` and
`cgs::ui::controls::Button`. The old `compositor::preview` and
`compositor::switcher` modules and the cover types moved to the paths above.
Enable both `cover` and `screencapture` if you need both APIs.

```sh
cargo run --features ui --example tab_bar
cargo check --features compositor --lib
cargo test --all-features
```

## Window previews

Window previews can use the standalone/attached Metal `PreviewCompositor`, or
`PreviewLayer` to present the same captured IOSurfaces directly in an existing CA
hierarchy. A compositor with an empty visual scene owns capture only; its
`captured_frame` handles feed `PreviewLayer::set_frame`. Moving the CA tree never
submits Metal work or reconfigures capture. Layers pin their capture samples and
keep previous samples alive through the replacing CA transaction.

The native `metal_preview --self-test 2 5 --surface-probe OUT` harness checks parked
sources and stopped-capture transforms without GPU submissions. Validate its
screenshots with `uv run --with pillow python benchmarks/check_scroll.py OUT --surfaces`.

License: GPL-3.0.

## Choosing tabs and segments

Use `ui::tabs::TabSelector` for glass pill tabs and settings choices (including icon
choices such as Top/Bottom). It uses AppKit’s tab-strip component, including its
rounded selection, tracking, and accessibility. `ui::controls::SegmentedControl` is
for conventional segmented controls; wrapping it in `GlassEffectView` does not
turn its rectangular selection into native glass tabs. Do not stack glass behind
a `TabSelector` or override its segment style.

## Numeric inputs

`NumberField` includes native up/down stepping in its input bezel. Units belong
outside the bezel: use `NumberField::unit_field` or `SettingsRow::suffix`.
`NumberSlider` hides the redundant stepper automatically. When composing a slider
and field manually, call `field.hide_stepper()`. Size the numeric field itself,
not the combined field-and-unit wrapper, so units retain their natural width.

## Settings presentation ownership

Keep fonts, colors, spacing, control sizing, glass treatments, and native bezel
configuration in CGS. Applications supply labels, action data, state, and persistence.
For shortcut managers use `ui::settings::ActionPicker`, `ShortcutEditor`, `ShortcutRow`,
and `ShortcutPresentation` rather than recreating their layout or styling with
AppKit setters in the application. Complex option forms retain their own labels;
single parameter controls use the editor's compact label/value row.

Use `CommandForm` for structured command arguments. Keep raw syntax in
`AdvancedCommandEditor`, which provides an explicit disclosure and multiline
editor; do not show serialized commands in a single-line options field.
