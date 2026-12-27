+++
title = "Cameras"
description = "Snapshots, settings, and the alarm in UniFi Protect"
weight = 9
+++

`unifly protect` talks to UniFi Protect on the same console, and keeps working when the Network application is down. It needs an API key: a local one, or a Site Manager key through the cloud.

## Look

```bash
unifly protect cameras list                      # Names and states
unifly protect cameras get "Front Door"          # Every setting of one camera
unifly protect nvr                               # The recorder
unifly --all-sites protect cameras list          # Cameras at every site
```

Sensors, lights, chimes, sirens, speakers, relays, viewers, live views, bridges, fobs, link stations, and alarm hubs have the same `list` and `get`. Name a device by its name, ID, or MAC address. If two share a name, unifly lists both and stops.

## Take a snapshot

```bash
unifly protect cameras snapshot "Front Door"                      # front-door-<time>.jpg
unifly protect cameras snapshot "Front Door" --out door.jpg
unifly protect cameras snapshot "Front Door" --package            # A doorbell's package camera
unifly protect cameras snapshot "Yard" --high-quality --out -     # Bytes to stdout
```

`--high-quality` fails on cameras that cannot take a full HD still. Leave it out to get the size the camera offers.

## Change a setting

Read the camera first, then send only the fields to change. The change applies at once.

```bash
unifly protect cameras get "Front Door" -o json
unifly protect cameras set "Front Door" --data '{"micVolume": 40}'
unifly protect cameras ptz "Yard" goto 1
```

## The alarm

```bash
unifly protect arm list
unifly protect arm enable                        # Asks first
unifly protect arm disable
```

These fail while Protect uses its global alarm manager.

## Not covered

unifly does not play live video or export recordings. For anything else in the Protect Integration API, `unifly protect api v1/meta/info` sends a raw request. Methods other than GET ask first.
