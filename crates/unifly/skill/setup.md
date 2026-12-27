## Set up access

You never need to see the key. The user creates it and saves it to a file; you pass
the path. Do not ask for a key in the conversation, read the file, or put a key in a
command: `--api-key` ends up in the process list and the shell history.

First check what is there: `unifly config profiles` and `unifly doctor`.

## Site Manager: one key for every console

1. Ask the user to create a key at <https://unifi.ui.com> under **Settings > API
   Keys**, and to save it from their own terminal. Nothing they type is shown:

   ```bash
   mkdir -p ~/.config/unifly
   install -m 600 /dev/null ~/.config/unifly/cloud.key   # Empty, and only yours
   (read -rs key; printf '%s\n' "$key" > ~/.config/unifly/cloud.key)
   ```

2. See which consoles the key reaches. This saves nothing:

   ```bash
   unifly config cloud-setup --key-file ~/.config/unifly/cloud.key \
     --all-consoles --dry-run -o json
   ```

3. Agree on short names with the user, then save the profiles:

   ```bash
   unifly config cloud-setup --key-file ~/.config/unifly/cloud.key --all-consoles \
     --name "Home Dream Machine=home" --name "Dream Router=cabin" \
     --default home -o json
   ```

   If this refuses `UNIFI_URL`, unset it: that address would get the key.

4. Run every command in `next_steps`. A `doctor` status of `ok` is done.

The config holds the path, not the key. Use `--console ID_OR_NAME` in place of
`--all-consoles` for some of them, and an ID when two consoles share a name. A rerun
that changes nothing reports `unchanged`. A profile that exists with other settings
stops the setup with exit 6 and nothing saved: show the user which one before you add
`--replace`. When choices are missing, `missing` lists the flags.

`--key-stdin` reads the key from a pipe into the OS keyring instead. It fails on a
machine without one, and it can wait on an unlock prompt.

New profiles can change things. For one that should only look, run
`unifly -p NAME config set read_only true`.

## A console on the local network

`unifly config init` is a wizard for the user to run. Without it, have the user save a
key from **Settings > Control Plane > Integrations** in UniFi Network the same way,
and write the profile:

```toml
[profiles.home]
controller = "https://192.168.1.1"
auth_mode = "integration"
api_key_file = "home.key"    # relative to the directory of config.toml
```

Consoles ship with a self-signed certificate. Set `ca_cert` to a CA file, or, when
the user accepts the risk, `insecure = true`. An API key does not carry live events;
`events watch` needs a password too.

## When it fails

- Exit 2 with `chmod 600`: other users can read the key file. Run the command shown.
- Exit 3: the key was rejected. A Site Manager key and a console key are not
  interchangeable. `UNIFI_API_KEY`, when set, is used in place of every saved key.
- `doctor` says `partial`: read `capabilities`. Without `session_http`, a cloud key
  lacks the grant for the console's private API; `unifly cloud whoami` shows it.
- Exit 7 from a cloud profile: the console is offline or not connected to Site
  Manager.
- An error about a redirect: the message names the address to use as the controller.
