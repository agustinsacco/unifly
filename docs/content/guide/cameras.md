+++
title = "Cameras"
description = "Snapshots, recordings, settings, and the alarm in UniFi Protect"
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

## Save recorded video

```bash
unifly protect cameras clip "Yard" --last-event                   # Latest motion, detection, or ring
unifly protect cameras clip "Yard" --duration 10m                 # The latest 10 minutes
unifly protect cameras clip "Yard" --start 09:20 --duration 90s
unifly protect cameras clip "Yard" --start 'yesterday 21:00' --end 'yesterday 23:30' --out night.mp4
```

Write a time as `09:20`, `9:20pm`, `'yesterday 21:00'`, `'2026-12-28 09:20'`, `'2h ago'`, or RFC 3339 such as `2026-12-28T14:20:00Z`. Times without a zone use the zone of your computer.

| Option          | Effect                                                          |
| --------------- | --------------------------------------------------------------- |
| `--quality low` | A small copy, about a tenth of the size, and faster to download |
| `--package`     | A doorbell's package camera                                     |
| `--out FILE`    | Another name or directory, or `-` for stdout                    |

- **Long clips need [ffmpeg](https://ffmpeg.org).** unifly downloads them in pieces and joins the pieces without re-encoding. Anything over 10 seconds, or 3 minutes in low quality, counts as long.
- **Joining needs room for the clip twice** while it runs.
- **Only you can open the file on Linux and macOS.** On Windows it gets the permissions of its folder, as snapshots do.
- **A clip can start a few seconds early,** at the nearest full frame.
- **A camera that records only on motion has gaps.** The clip leaves them out, and unifly says how much was recorded.
- **The last seconds may be missing.** The recorder needs up to about 15 seconds to make new video available.

Protect has no official API for recordings, so this uses the one behind its web app. A Protect update can break it.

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

unifly does not play live video. For anything else in the Protect Integration API, `unifly protect api v1/meta/info` sends a raw request. Methods other than GET ask first.
