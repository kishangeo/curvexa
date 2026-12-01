# Packaging Curvexa

Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>

| System | Package | How |
|---|---|---|
| Windows | `Curvexa_x.y.z_x64-setup.exe` (NSIS installer) | `cargo packager --release` in `apps/desktop` |
| Windows | `Curvexa_x.y.z.0_x64.msix` (Microsoft Store) | `packaging\msix\build-msix.ps1` |
| macOS | `Curvexa.app`, `Curvexa_x.y.z_aarch64.dmg` / `_x64.dmg` | `cargo packager --release` on a Mac |
| Linux | `curvexa_x.y.z_amd64.deb`, `Curvexa_x.y.z_x86_64.AppImage` | `cargo packager --release` on Linux |

Install the packager once with `cargo install cargo-packager --locked`. Packages go to
`target/packages` (MSIX to `target/msix`). `.github/workflows/release.yml` builds all of
them on GitHub's Windows, macOS and Linux machines when a `v*` tag is pushed.

Icons come from `assets/curvexa-logo.png`; after changing the logo run
`python packaging/make_icons.py`.

## Microsoft Store


1. In Partner Center, reserve the name **Curvexa**. Its *Product identity* page gives
   `Package/Identity/Name` and `Package/Identity/Publisher`.
2. Build with those values:
   `.\packaging\msix\build-msix.ps1 -IdentityName "<Name>" -Publisher "CN=<...>" -PublisherDisplayName "Kishan Tiwari"`
3. Upload `target\msix\Curvexa_<version>_x64.msix` in a new submission. The Store signs it.
   Curvexa is a full-trust desktop app (`runFullTrust`), which the submission must justify:
   it reads and writes the user's drawings anywhere on disk.

To try the package before submitting, build it with `-Sign`: this makes a self-signed
certificate (subject = Publisher), signs the package and writes `target\msix\Curvexa.cer`.
Import the `.cer` into *Local Machine > Trusted People* once, then double-click the `.msix`.

`makeappx` and `signtool` come from the Windows SDK; without it, the script fetches
Microsoft's `Microsoft.Windows.SDK.BuildTools` package from NuGet into `packaging\.tools`.

## macOS

The `.dmg` is unsigned: on first launch, right-click Curvexa and choose Open. For general
distribution, sign with a Developer ID certificate and notarise (`codesign`, `xcrun notarytool`);
cargo-packager does both when `APPLE_CERTIFICATE`, `APPLE_ID` and related variables are set.

## Linux

The `.deb` depends on GTK 3 (file dialogs), xkbcommon and OpenGL. The AppImage runs on most
distributions without installing.
