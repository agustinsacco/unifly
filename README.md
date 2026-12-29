<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/static/brand/logo-stacked.svg">
    <img src="docs/static/brand/logo-stacked-light.svg" alt="unifly" width="360">
  </picture>
</p>

<p align="center">
  Your UniFi networks and cameras, from the terminal.<br>
  <sub>One binary: a CLI for scripts and AI agents, and a live dashboard for people</sub>
</p>

<p align="center">
  <a href="#install">Install</a> •
  <a href="#connect">Connect</a> •
  <a href="#use">Use</a> •
  <a href="#ai-agents">AI agents</a> •
  <a href="#change-things-safely">Safety</a> •
  <a href="#documentation">Docs</a>
</p>

unifly manages UniFi networks and UniFi Protect cameras, directly or through Ubiquiti's Site Manager. One key can cover several consoles, even ones behind shared NAT.

This is a fork of [hyperb1iss/unifly](https://github.com/hyperb1iss/unifly), which does most of the work here. The fork adds:

- **Cameras:** `unifly protect` lists and configures UniFi Protect devices and saves snapshots and recorded video.
- **Every site at once:** `--all-sites` runs one read on every console.
- **More over the cloud:** NAT, switch ports, statistics, events, and settings work through Site Manager.
- **Agent safety:** setup without showing the key, `--read-only`, `unifly schema`, and JSON errors.

<p align="center">
  <img src="docs/images/tui-dashboard.png" alt="The unifly dashboard: a WAN traffic chart, a list of what needs attention, gateway and health status, access points, networks, top clients, and recent events" width="900">
</p>

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/agustinsacco/unifly/main/install.sh | sh    # Linux and macOS
```

```powershell
irm https://raw.githubusercontent.com/agustinsacco/unifly/main/install.ps1 | iex         # Windows
```

This installs the latest [release](https://github.com/agustinsacco/unifly/releases) and the agent skill. See [Installation](docs/content/guide/installation.md) to build with Cargo or pick a directory. The original project's Homebrew, AUR, and crates.io packages do **not** have the features above.

Try it with no hardware and no key:

```bash
unifly --demo-fleet devices list
unifly tui --demo-fleet          # Press q to quit
```

## Connect

**Through Site Manager**, from anywhere. Create a key at [unifi.ui.com](https://unifi.ui.com) under **Settings > API Keys**, then run the wizard:

```bash
unifly config cloud-setup
```

**On the local network.** Create a key in UniFi Network under **Settings > Control Plane > Integrations**, then run:

```bash
unifly config init
```

Both save a named profile and keep the key in your system keyring. Check it with `unifly doctor`. Scripts and agents can [set up without the wizard](docs/content/guide/cloud.md#set-up-without-the-wizard).

| Connection        | Reaches                                                      |
| ----------------- | ------------------------------------------------------------ |
| Site Manager key  | Every console the key can see. No live events                |
| Local API key     | One console. No live events                                  |
| API key and login | One console, live events included                            |
| Login only        | One console, without cameras, networks, or firewall policies |

## Use

```bash
unifly devices list                              # Default profile
unifly -p cabin clients list --all               # Another profile, every row
unifly --all-sites system health                 # Every console
unifly protect cameras snapshot "Front Door"     # Save a JPEG here
unifly protect cameras clip "Yard" --last-event  # Save the latest event as MP4
unifly firewall audit --source-zone External     # What the internet can reach
unifly networks list -o json | jq '.[].name'     # JSON for scripts
unifly tui                                       # The dashboard
```

| Area         | Commands                                                                           |
| ------------ | ---------------------------------------------------------------------------------- |
| **Devices**  | `devices`, `topology`, `stats`, `system`                                           |
| **Clients**  | `clients`, `hotspot`, `dpi`                                                        |
| **Network**  | `networks`, `wifi`, `dns`, `vpn`, `wans`, `radius`, `countries`                    |
| **Security** | `firewall`, `nat`, `acl`, `traffic-lists`                                          |
| **Cameras**  | `protect`                                                                          |
| **Activity** | `events`, `alarms`                                                                 |
| **Sites**    | `cloud`, `sites`, `settings`, `admin`                                              |
| **Tool**     | `config`, `doctor`, `schema`, `skill`, `api`, `tui`, `completions`, `check-update` |

Add `--help` to any command. The [CLI reference](docs/content/reference/cli.md) has the details.

## AI agents

```bash
unifly skill --install             # ~/.agents/skills
unifly skill --install --claude    # Claude Code
```

This installs one small skill that tells an agent to run `unifly skill`. The guide is built into the binary, so it always matches your version, and the agent loads only what it needs:

| Command                          | Gives an agent                                          |
| -------------------------------- | ------------------------------------------------------- |
| `unifly skill`                   | Which command answers which question, and the JSON keys |
| `unifly skill setup`             | How to connect a console without seeing the key         |
| `unifly skill commands firewall` | Notes and commands for one family                       |
| `unifly skill workflows`         | Recipes for audits, outages, and changes                |
| `unifly schema wifi update`      | Whether a command changes something, as JSON            |

More in the [agent guide](docs/content/guide/agents.md).

## Change things safely

```bash
export UNIFI_READ_ONLY=1                         # Refuse every change in this shell
unifly -p cabin config set read_only true        # Or always, for one profile
unifly acl update "$RULE_ID" --destination-port 443 --dry-run
```

- Deletes, restarts, and upgrades ask first. **Other changes apply at once**, WiFi and VLAN edits included.
- `--dry-run` previews switch ports, ACL rules, and firewall policies. Other commands have no preview yet.
- Read-only mode prevents mistakes. It doesn't limit the key itself: for that, create a key with read access only.
- unifly never sends a change twice by itself. After a timeout, look before you try again.

## Documentation

| Start here                                                 | Look up                                                |
| ---------------------------------------------------------- | ------------------------------------------------------ |
| [Quick start](docs/content/guide/quick-start.md)           | [CLI reference](docs/content/reference/cli.md)         |
| [Several sites](docs/content/guide/cloud.md)               | [Configuration](docs/content/guide/configuration.md)   |
| [Cameras](docs/content/guide/cameras.md)                   | [Authentication](docs/content/guide/authentication.md) |
| [Agents](docs/content/guide/agents.md)                     | [Dashboard](docs/content/reference/tui.md)             |
| [Switch ports as code](docs/content/guide/switch-ports.md) | [Troubleshooting](docs/content/troubleshooting.md)     |

Building on it? The [`unifly-api`](docs/content/reference/library.md) crate is the Rust library underneath, and [Architecture](docs/content/architecture/_index.md) explains how it fits together.

## Develop

```bash
git clone https://github.com/agustinsacco/unifly.git
cd unifly
just check                       # Format, lint, and test: run before every commit
just cli --demo-fleet devices list
```

You need [just](https://github.com/casey/just) and Node.js. No controller is needed. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Credits

unifly is made by [Stefanie Jane](https://github.com/hyperb1iss) and [contributors](https://github.com/hyperb1iss/unifly/graphs/contributors). If it helps you, [sponsor the original project](https://github.com/sponsors/hyperb1iss). Licensed under [Apache-2.0](LICENSE).
