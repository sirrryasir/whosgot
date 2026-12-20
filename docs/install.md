# Install

Pick one. Each of them gives you a single program called `whosgot`.

## Linux and macOS

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/sirrryasir/whosgot/releases/latest/download/whosgot-installer.sh | sh
```

The script puts the program in `~/.local/bin` and adds that folder to your `PATH`. Open a new terminal afterwards.

## Windows

In PowerShell:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/sirrryasir/whosgot/releases/latest/download/whosgot-installer.ps1 | iex"
```

There is also an `.msi` on the [releases page](https://github.com/sirrryasir/whosgot/releases/latest).

## Package managers

```sh
# Homebrew, on macOS and Linux
brew install sirrryasir/tap/whosgot

# Arch Linux, from the AUR
yay -S whosgot-bin

# Rust 1.95 or newer
cargo install whosgot --locked

# Nix, without installing
nix run github:sirrryasir/whosgot
```

## Check that it works

```sh
whosgot version
whosgot doctor
```

`doctor` says what whosgot can read on your machine, and what the system hides from it.

## Shell completion

The AUR package and Homebrew set this up for you. For the other ways, print the script for your shell and save it where the shell looks for completions:

```sh
whosgot completions zsh
```

It knows `bash`, `zsh`, `fish`, `powershell`, `elvish` and `nushell`.

## If your system warns about the download

The programs are not signed, because signing certificates cost money every year. A download made with a browser can show a warning.

- **macOS** says it cannot verify the developer. Open System Settings, then Privacy & Security, and choose Open Anyway. The install script, Homebrew and `cargo install` normally avoid this warning.
- **Windows** may show "Windows protected your PC". Choose More info, then Run anyway.

You can check first that a download is complete and unchanged. Every file on the releases page has a `.sha256` file next to it.

## Update and remove

| Installed with | Update | Remove |
|---|---|---|
| Install script | Run the script again | Delete `~/.local/bin/whosgot` and `~/.config/whosgot` |
| Homebrew | `brew upgrade whosgot` | `brew uninstall whosgot` |
| AUR | `yay -Syu` | `yay -R whosgot-bin` |
| Cargo | `cargo install whosgot --locked` | `cargo uninstall whosgot` |
| MSI | Run the new `.msi` | Windows Settings, Installed apps |
