+++
title = "Installation"
description = "Build this fork with Cargo, or install the original"
weight = 1
+++

## Install This Fork

You need [Rust](https://rustup.rs/) 1.94 or newer and a C compiler. On Linux, also install the `lld` linker, `pkg-config`, and the D-Bus headers.

```bash
sudo apt install lld pkg-config libdbus-1-dev    # Debian and Ubuntu
cargo install --locked --git https://github.com/agustinsacco/unifly unifly
```

The binary goes in `~/.cargo/bin`. For the CLI without the dashboard, add `--no-default-features --features cli`. Run the same command with `--force` to update.

From a checkout:

```bash
git clone https://github.com/agustinsacco/unifly.git
cd unifly
cargo build --workspace --release
# Binary at target/release/unifly
```

## Install the Original

The fork has no prebuilt binaries. The original project does, but they do **not** have cameras, `--all-sites`, read-only mode, `schema`, or setup from a key file.

| Method       | Command                                                                                |
| ------------ | -------------------------------------------------------------------------------------- |
| Linux, macOS | `curl -fsSL https://raw.githubusercontent.com/hyperb1iss/unifly/main/install.sh \| sh` |
| Windows      | `irm https://raw.githubusercontent.com/hyperb1iss/unifly/main/install.ps1 \| iex`      |
| Homebrew     | `brew install hyperb1iss/tap/unifly`                                                   |
| Arch (AUR)   | `yay -S unifly-bin`                                                                    |
| Cargo        | `cargo install unifly`                                                                 |

The Linux binaries need glibc 2.28 or newer. On Alpine and Intel Macs, use Cargo.

## Shell Completions

```bash
# Bash
mkdir -p ~/.local/share/bash-completion/completions
unifly completions bash > ~/.local/share/bash-completion/completions/unifly
```

```bash
# Zsh: needs `fpath+=~/.zfunc` above `compinit` in ~/.zshrc
mkdir -p ~/.zfunc
unifly completions zsh > ~/.zfunc/_unifly
```

```bash
# Fish
mkdir -p ~/.config/fish/completions
unifly completions fish > ~/.config/fish/completions/unifly.fish
```

```powershell
# PowerShell: add this line to $PROFILE to keep it
unifly completions powershell | Out-String | Invoke-Expression
```

## Agent Skill

Coding agents find unifly through a small discovery skill. Cargo does not
install it, so add it yourself:

```bash
unifly skill --install
```

It lands in `~/.agents/skills/unifly/SKILL.md`. See
[AI Agents](@/guide/agents.md) for Claude Code and other directories.

## Verify

```bash
unifly --version
unifly --demo-fleet devices list
```

The demo lists devices on a fictional network, including the offline access point `ap-dock`. No credentials are needed.

## Update checks

Run `unifly check-update` to compare your installed version with the latest stable release on GitHub. The check never installs anything.

{% <warning> %}
The check looks at the original project's releases. If you install one of those over this fork, you lose the fork's features. Update the fork with `cargo install` as above, and set `UNIFLY_NO_UPDATE_CHECK=1` to stop the notices.
{% </warning> %}

The dashboard and interactive controller commands with table output check in the background. After a successful check, unifly waits 24 hours before checking again. You never have to wait for GitHub. The check uses a separate HTTPS connection and sends no controller details or credentials.

Set `UNIFLY_NO_UPDATE_CHECK=1` to disable automatic checks. You can still run `unifly check-update` manually. Automatic checks skip CI, demo modes, pipelines and offline commands. You can also suppress a check with `--quiet`.

## Next Steps

- [Quick Start](@/guide/quick-start.md) walks you through connecting a local controller or Site Manager.
- [Authentication](@/guide/authentication.md): choose the right auth mode
- [Troubleshooting](@/troubleshooting.md): if something goes wrong
