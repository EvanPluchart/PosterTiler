<p align="center">
  <img src="logo/postertiler-icon.svg" alt="" width="96">
</p>

<h1 align="center">PosterTiler</h1>

<p align="center">
  Turn any image into a giant poster, printed on ordinary A4 sheets.<br>
  A native Windows app, written in Rust with GPUI.
</p>

<p align="center">
  <a href="https://github.com/EvanPluchart/PosterTiler/actions/workflows/ci.yml"><img src="https://github.com/EvanPluchart/PosterTiler/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/EvanPluchart/PosterTiler/releases/latest"><img src="https://img.shields.io/github/v/release/EvanPluchart/PosterTiler" alt="Latest release"></a>
</p>

<img src="docs/screenshot.jpg" alt="PosterTiler showing a mountain landscape split into numbered A4 sheets, next to the poster size settings" width="100%">

Pick an image and a size. PosterTiler works out how many sheets it takes and writes a PDF, one A4 page per
sheet, at real scale. Print it, trim the margins, and put the sheets together.

- **Any size**: 50 cm, 2 m, or your own width and height. The image keeps its proportions unless you choose to
  crop it.
- **As few sheets as possible**: portrait or landscape pages, whichever needs less paper.
- **Easy to assemble**: crop marks and a sheet number in the margins, and an optional first page with a plan of
  the whole poster.
- **Honest about quality**: it tells you from what distance the image will look sharp.
- **Your images stay on your computer**: nothing is uploaded.

The app's interface is in French for now.

## Install

Get the [latest release](https://github.com/EvanPluchart/PosterTiler/releases/latest) for Windows 10 or 11 (64-bit):

| File | |
|---|---|
| `PosterTiler-<version>-windows-x86_64-setup.exe` | Installer, for your account only, no administrator rights |
| `PosterTiler-<version>-windows-x86_64.zip` | Nothing to install: unzip it and run `PosterTiler.exe` |

The files are not signed, so Windows SmartScreen may warn you: click **More info**, then **Run anyway**. You can
compare a file with the release's `SHA256SUMS` first.

## Print and assemble

1. Print the PDF at **100 % (actual size)**, not "fit to page". Try one sheet first and check it with a ruler.
2. Cut along the crop marks. The last column and row often have a wider blank strip to remove.
3. Lay the sheets out in order, using the plan, and tape them from behind.

To glue instead, leave the margin on one side of each sheet and stick its neighbour on top.

## Updates

PosterTiler asks GitHub for the latest release at launch and every 6 hours, with a single request that carries no
identifier. When there is a newer version, you choose whether to install it. The installer is downloaded over HTTPS
and only runs if it matches the release's SHA-256 checksum; PosterTiler then restarts.

Set the environment variable `POSTERTILER_NO_UPDATE_CHECK` to turn the checks off.

## Build from source

You need [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```powershell
git clone https://github.com/EvanPluchart/PosterTiler
cd PosterTiler
cargo run --release
```

`cargo test` runs the tests. `scripts/bundle-windows.sh` builds the installer and the zip (Git Bash, Inno Setup 6
and 7-Zip).

### Release

1. Set the new version in `Cargo.toml` (`year.month.number`), run `cargo check` to update `Cargo.lock`, commit
   and push.
2. Tag it: `git tag -a v2026.12.1 -m "PosterTiler 2026.12.1"`, then `git push origin v2026.12.1`.
3. GitHub Actions builds the packages and opens a **draft** release. Try them, then publish the draft: installed
   copies are offered the update from then on.

## Licence

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. The icons are from
[Lucide](https://lucide.dev) (ISC).
