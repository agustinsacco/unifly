---
name: unifly
description: >-
  Inspect and manage UniFi networks and UniFi Protect cameras with the unifly CLI:
  devices, clients, VLANs, WiFi, firewall, VPN, switch ports, site settings, camera
  snapshots, recorded video and settings, on one console or on several at once. Use for UniFi setup,
  configuration, monitoring, security review, and troubleshooting. It does not play
  live video.
---

# unifly

Before using unifly, load the guide shipped with the installed binary:

```bash
unifly skill
```

It has the commands, JSON fields, and safety rules, and says which further topic to
load. `unifly skill setup` connects a console without showing you the key. Both work
offline, with nothing configured.

If the executable is missing, install unifly using the project's installation
instructions: <https://github.com/agustinsacco/unifly#install>. If `skill` is an
unknown command, the installed binary predates runtime guidance; update it to a
release that supports `unifly skill`. Until then, use that binary's `--help` for
syntax and avoid assuming the latest online guide matches its behavior.
