# Failure-injection fixtures

Each directory is a config generation in the shape `headwire-safety` expects:
a `config/` subdirectory holding complete `/etc/config` file contents, tarred
and handed to `ubus call headwire.safety apply`.

```sh
tar -czf /tmp/fixture.tar.gz -C test/scenarios/sever-management config
ubus call headwire.safety apply '{"tarball":"/tmp/fixture.tar.gz"}'
```

Both fixtures are *valid* configuration. Nothing here is malformed, and no
amount of parsing or local health checking would reject either one — that is
the point. Design §6.4 exists because the damage a config does is only visible
from outside the device.

## sever-management

Applies cleanly, leaves the device healthy by every local measure, and removes
the path the confirm has to travel. No confirm arrives, the 90 s window
expires, `lastgood` is restored.

Verifies: §6.4 steps 4-6. Expect one LOG_CRIT `commit-confirm window expired
with no confirm, rolling back` and the device reachable again inside ~90 s plus
reload time.

## reboot-loop

The case the 90 s timer cannot catch, because the device is gone before it
fires. Recovery has to come from the persistent boot counter instead.

Verifies: §6.4 boot-loop recovery. Expect `bootcount` to reach 4, `lastgood`
restored, and — if `lastgood` is also bad — 6 and the bootstrap config.

**Unverified, and deliberately not worked around:** the reboot trigger in this
fixture sets `watchdog_timeout '1'` so procd cannot pet the hardware watchdog
in time. Whether that reliably reboots depends on the target having a hardware
watchdog procd actually drives, which §12 does not cover and which nobody has
checked. The counter is what is under test, not the mechanism — so if the
fixture does not loop on a given target, the harness should inject the reboot
directly rather than tuning this file into something that happens to work on
one board.

## Automated harness

All 18 failure-injection scenarios from `doc/design.md` §10 plus 4 security
regression scenarios are executed by [`../harness/run.sh`](../harness/run.sh)
(with `--driver sim` for CI and `--driver rig` for a 4-WIRE + smart PDU +
managed switch bench). See [`../harness/README.md`](../harness/README.md) for
usage, hardware-rig environment variables, and the `metrics.json` schema.
