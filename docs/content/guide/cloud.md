+++
title = "Cloud & Site Manager"
description = "Fleet queries and connector-routed control through Ubiquiti's cloud"
weight = 5
+++

Use [Site Manager](https://unifi.ui.com) to reach UniFi consoles from outside their local networks. One key covers every console it can see. **Fleet queries** ask Site Manager about all of them. The **cloud connector** runs regular commands on one console.

{% <mermaid> %}
graph LR
UNIFLY["unifly"] --> FLEET["Fleet API<br/><i>api.ui.com/v1</i>"]
UNIFLY --> CONN["Cloud Connector<br/><i>/v1/connector/consoles/{host_id}</i>"]
FLEET --> ALL["All consoles:<br/>hosts, sites, devices, ISP, SD-WAN"]
CONN --> ONE["One console:<br/>Network and Protect commands"]

    style FLEET fill:#80ffea,color:#0a0a0f
    style CONN fill:#ff6ac1,color:#0a0a0f

{% </mermaid> %}

## Setup

You need a console running firmware 5.0.3 or newer and a Site Manager API key. To create the key, sign in to [unifi.ui.com](https://unifi.ui.com), open **Settings > API Keys**, and select **Create New API Key**. Copy it right away, because it is shown only once. A key from a personal account reaches the consoles you own. An organization key reaches every console in the organization.

If you normally set `UNIFI_URL` or `UNIFI_API_KEY` for a local controller, open a shell without those overrides first. Then run the wizard.

```bash
unifly config cloud-setup
```

1. Paste the Site Manager key at the hidden prompt and choose the OS keyring. The wizard also offers plaintext storage. If `UNIFI_API_KEY` is already set, you can use it without storing the key itself.
2. Pick a console and site. The wizard selects a single result automatically. If the connector returns no sites, check that the console is online and your key has Network access. The wizard leaves your profiles unchanged.
3. Choose a profile name and decide whether to make it the default. The examples below use `cloud`. Substitute your profile name if you chose another.

A saved profile with the key in the OS keyring looks like this.

```toml
[profiles.cloud]
auth_mode = "cloud"
host_id = "ABC123..."       # The chosen console
site = "default"
```

### Set up without the wizard

A script or an agent can set up every console from a key file. Save the key yourself; what you type is not shown:

```bash
mkdir -p ~/.config/unifly
install -m 600 /dev/null ~/.config/unifly/cloud.key   # Empty, and only yours
(read -rs key; printf '%s\n' "$key" > ~/.config/unifly/cloud.key)
```

Then name the consoles. `--dry-run` shows the result and saves nothing.

```bash
unifly config cloud-setup --key-file ~/.config/unifly/cloud.key --all-consoles --dry-run
unifly config cloud-setup --key-file ~/.config/unifly/cloud.key --all-consoles \
  --name "Home Dream Machine=home" --name "Dream Router=cabin" --default home
```

| Flag                             | Does                                                                    |
| -------------------------------- | ----------------------------------------------------------------------- |
| `--key-file PATH`                | Saves the path as `api_key_file`. The key stays in the file             |
| `--key-stdin`                    | Reads the key from a pipe and stores it in the OS keyring               |
| `--all-consoles`, `--console ID` | Chooses consoles, by ID or name. Not needed when the key sees only one  |
| `--name CONSOLE=NAME`            | Names a profile. Otherwise the console's name is used                   |
| `--default NAME`                 | Sets the default profile                                                |
| `--replace`                      | Allows it to overwrite an existing profile. `read_only` stays as it was |

With any of these flags the command never asks. `-o json` returns the profiles and the `next_steps` to run. Running it again changes nothing. No flag takes the key itself, because other users can see a command's arguments.

The key file must be yours and closed to others (`chmod 600`). Windows permissions are not checked. A locked keyring may ask you to unlock it when you use `--key-stdin`.

### Notes

The default endpoint is `https://api.ui.com`. Cloud profiles use system TLS verification even if you set `insecure` or `ca_cert` for local consoles.

## Verify the connection

Use these read-only checks before changing anything.

1. Run `unifly -p cloud cloud whoami`. Check the key expiry and look for `network` under `connector`. Review account identifiers before sharing JSON output.
2. Run `unifly -p cloud cloud hosts`. Find your console and verify its ID and status. A working fleet key alone does not prove the console is reachable.
3. Run `unifly -p cloud doctor`. Confirm the site and look for a successful **Cloud connector** check. See [Troubleshooting](@/troubleshooting.md) if the check fails.
4. Run `unifly -p cloud devices list`, then `unifly -p cloud tui` and press `2` for Devices. Check that you recognize the same devices in both views. The dashboard polls the connector. Live events require a direct session.

## Fleet Queries

Fleet queries need only a Site Manager key. Select a cloud profile or supply the key through `UNIFI_API_KEY`. Fleet commands leave saved local controller keys on your machine.

```bash
unifly -p cloud cloud hosts                      # Consoles the key can see
unifly -p cloud cloud hosts get <ID>             # One console in detail
unifly -p cloud cloud sites                      # Sites across the whole fleet
unifly -p cloud cloud devices                    # Devices across every console
unifly -p cloud cloud devices --host <ID>        # Scope to one console (repeatable)
unifly -p cloud cloud isp                        # ISP metrics
unifly -p cloud cloud isp --type 1h              # Hourly metrics
unifly -p cloud cloud isp query --sites site-a,site-b
unifly -p cloud cloud sdwan                      # SD-WAN configs
unifly -p cloud cloud sdwan get <ID>
unifly -p cloud cloud sdwan status <ID>
```

## Connector-Routed Commands

With `auth_mode = "cloud"`, regular commands use the console identified by `host_id`.

```bash
unifly -p cloud networks list
unifly -p cloud firewall policies list
unifly -p cloud wifi list
```

### How `host_id` Resolves

Unifly checks `--host-id` or `UNIFI_HOST_ID` first, then the variable named by `host_id_env`, then the saved `host_id`. If none is set, unifly asks the fleet API.

- If the key sees **one console**, unifly uses it.
- If the key sees several consoles and you **own exactly one**, unifly uses the one you own.
- Otherwise, select a console with `--host-id` or save it with `unifly -p cloud config set host_id <ID>`.

### Switching Sites

The `cloud switch` command changes the saved site in the selected profile. Use a site name, internal reference or UUID. If two sites have the same display name, use the internal reference or UUID.

```bash
unifly -p cloud cloud switch "Branch Office"
```

## Every Console at Once

Add `--all-sites` to a read to run it on every console the key can reach. Each answer names its console. JSON and YAML output is one document with an entry per console.

```bash
unifly -p cloud --all-sites devices list
unifly -p cloud --all-sites protect cameras list -o json
```

If one console fails, the others still answer and the command exits with an error. Commands that change something are refused, and so are a few reads that make sense on one console only: pick one with `--profile`. Tell consoles apart by console ID, because two consoles can report the same site ID.

## What Needs a Direct Connection

The connector also proxies the Session API when the key's grant covers the console's private API. `unifly cloud whoami` shows the grant. Statistics, events, NAT, switch ports, site settings, and VPN commands then work like they do on the local network.

The live event WebSocket is not proxied, so `events watch` needs a direct `session` or `hybrid` profile.

## Request Limit

Site Manager allows each console 100 requests a minute. Commands that load the full inventory send about 20, plus one for each network and device. When a console reaches the limit, unifly prints a warning, waits, and continues the read. It gives up after a minute, or at once when the console asks for a longer wait. File downloads do not wait. It never sends a write again: run that command again yourself.

## Next Steps

- [Authentication](@/guide/authentication.md): how cloud mode fits next to the other three modes
- [CLI Commands](@/reference/cli.md): the condensed cloud command list
- [Troubleshooting](@/troubleshooting.md): host_id ambiguity and permission-scoped keys
