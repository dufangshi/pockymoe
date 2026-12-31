# Device monitoring

`GET /api/device/metrics` returns a camelCase `DeviceMetricsDto`. The device
Supervisor collects CPU and memory locally, and the relay forwards the endpoint
through normal authenticated transport. Owners and device-scoped grants may read
it; thread/workspace-scoped grants cannot inspect the host.

The response also carries a fresh `backend` object for this Supervisor.
`sourceControlWorker` reports `starts`, `active` and `scans` for pull request
monitoring. `database` includes `readerCount` and two groups, `readers` for
history snapshots and `writer` for all access through the shared connection.
Each reports `calls`, `active`, `waitUs`, `maxWaitUs`, `holdUs` and `maxHoldUs`.
Reader wait includes blocking-pool scheduling. Totals and maxima accumulate
since startup. Compare two samples for rates. No query text, names, paths or
identifiers are included.

CPU percentages use native counter differences through `sysinfo`, shared between
readers. First use, and reopening after a pause longer than 15 seconds, warm the
counter for one second. `sampleWindowMs` describes the averaging interval.
Basic readings cache for two seconds; optional hardware sensors cache for ten.
The dashboard collector stops when nobody is viewing the device.

Memory uses native total and available physical RAM in bytes; used memory is
total minus available, including reclaimable memory according to the OS. Swap
or the page file is separate. WSL reports the Linux VM rather than Windows host
RAM. Containers expose OS-visible CPU/RAM plus available cgroup limits separately.

| System  | CPU and RAM                             | Optional GPU/power sources                                                                                                             |
| ------- | --------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------- |
| Linux   | Native system counters, per logical CPU | NVIDIA driver; DRM utilization/VRAM and hwmon GPU watts; RAPL CPU package energy deltas; coretemp/k10temp temperatures                                                |
| Windows | Native system counters, per logical CPU | NVIDIA driver; WDDM engine counters (busiest engine per adapter); CPU package watts/temperature from an existing LibreHardwareMonitor WMI provider |
| macOS   | Native system counters, per logical CPU | IORegistry GPU utilization; native SMC/IOHID CPU temperatures; `powermetrics` CPU/GPU watts if accessible                                                                 |
| WSL     | Linux VM counters, per logical CPU      | WSL NVIDIA driver where supported; host power is usually unavailable                                                                   |

On Linux (including WSL) and Windows, the first NVIDIA hardware sample loads
the driver's NVML library. All readers share one session. The worker reads
utilization, VRAM bytes and board power on demand, waits between requests and
releases the session when the monitor is dropped. It never runs `nvidia-smi`.
Missing sensors leave their individual readings unavailable. If the driver
is missing or all adapters become inaccessible, sampling can open a new
session after one minute. A driver call that takes longer than five seconds
times out for the reader. Further attempts back off for one minute and reuse
the same worker, so a hung driver cannot create a backlog of threads.

Power is measured watts, never thermal design power or an estimate from CPU
utilization. Package/board readings can include more than CPU/GPU compute units;
they are not total device power and must not be added to estimate wall power.
Unsupported, malformed, permission-denied or timed-out sensor readings are null,
with a reason. Zero remains a valid measured value. RAPL collects only package
domains and handles one counter wrap; long gaps re-prime rather than guess wraps.
The app does not install drivers, change sensor permissions or ask for a password.
macOS can use an already-authorized noninteractive `sudo -n` for powermetrics.
Linux can similarly read the specific energy counters through already-authorized
`sudo -n /usr/bin/cat -- ...`; failed privileged probes back off for one minute.
MSR and MMIO representations of the same `package-N` are alternatives, never
added together. CPU hwmon power (`zenpower` / `fam15h_power`) is a fallback. The
first/reopened readable RAPL sample warms for one second and returns watts.

CPU temperature uses CPU-only hwmon drivers or CPU thermal zones on Linux;
package/Tdie values take precedence over core values. SSD, Wi-Fi and generic ACPI
thermal zones are excluded. macOS uses sysinfo’s native Intel SMC / Apple Silicon
IOHID reader, with Intel powermetrics SMC temperatures as a fallback. Windows
uses CPU Package/Tdie temperatures from LibreHardwareMonitor when installed.
`cpuTemperature` includes Celsius, source/reason and individually labeled sensors.
On Linux, coretemp's `Core <id>` readings are matched to logical CPUs through
`/sys/devices/system/cpu/cpu<N>/topology/{physical_package_id,core_id}` and sent as
`cpu.cores[].celsius`; hybrid Intel parts number physical cores sparsely, so the
order of the sensors is not the order of the CPUs. Each core chart shows its
temperature; without per-core readings the UI lists the sensors under the
expanded CPU row instead. An unavailable reading shows
a small "not available" mark whose tooltip and accessible name carry the reason;
a missing RAPL permission links the mark to the setup below.

The compact monitor shows labelled percentages, never a bare figure: `CPU`
and memory (`内存` / `Mem`) utilization on its first row and, when a GPU reports
telemetry, `GPU` and VRAM (`显存` / `VRAM`) utilization on a second, in two
aligned columns. Used/total capacities live in the dialog. A reading at 90% or
more uses the theme's danger color; missing or stale readings show a dash. On a
classic phone top bar narrower than 400px only the CPU reading stays, so the
icon buttons keep their size.

The compact readout refreshes every fifteen seconds (a card on the Devices
overview every sixty), and only while it is on screen: a card scrolled away or
the readout in a collapsed sidebar does not read. Opening the monitor uses a
five-second cadence. Sample age and stale-state checks share those reads without
a separate per-second clock. Hidden pages stop
their monitoring timers and abort outstanding reads; visibility, or the readout
coming back into view, restores a sample at once when the last one is a full
interval old. The expanded harness breakdown keeps its three-second cadence
and runtime-event refresh only while the monitor is visible.

## Linux sensor access

RAPL `energy_uj` is commonly root-readable only. An interface being present does
not imply the Supervisor account can read it. Neither switching from sysfs to
MSR/perf nor installing `sensors` bypasses that permission. Do not grant blanket
root access to the Supervisor, expose all MSRs, or use TDP/limits as measured power.

An administrator can grant the Supervisor’s existing private group read access
to just the CPU package counter. For the audited Ubuntu host (user/group
`ubuntu`, package `intel-rapl:0`), the commands are:

```bash
sudo chgrp ubuntu /sys/class/powercap/intel-rapl:0/energy_uj
sudo chmod g+r /sys/class/powercap/intel-rapl:0/energy_uj
```

For other hosts, first verify the service user/group and each zone’s `name`;
authorize each physical package. These sysfs permissions reset on boot. For a
persistent setup, an administrator can install a narrow udev rule (substitute
the intended group) and trigger existing powercap devices:

```udev
ACTION=="add", SUBSYSTEM=="powercap", KERNEL=="intel-rapl:*", ATTR{name}=="package-*", RUN+="/usr/bin/chgrp ubuntu /sys%p/energy_uj", RUN+="/usr/bin/chmod g+r /sys%p/energy_uj"
```

Save under `/etc/udev/rules.d/99-pockymoe-rapl.rules`, then run
`sudo udevadm control --reload-rules` and
`sudo udevadm trigger --subsystem-match=powercap --action=add`. The collector
retries ordinary reads on the next hardware sample, without a Supervisor restart.

## macOS sensor access and limits

`powermetrics` is an Apple-provided interface but normally requires administrator
access. The collector chooses Apple Silicon CPU/GPU samplers or Intel CPU/SMC
samplers, with a CPU-only fallback if optional samplers are absent. An existing,
restricted sudo policy for the exact read-only command can permit the fallback;
Pockymoe never prompts for a password or edits that policy. Native
temperature availability varies by chip/macOS version, even with administrator
access; absent sensors remain null. IOReport Energy Model can provide unprivileged
Apple Silicon energy data on some versions, but is a private ABI; this collector
does not claim support or infer watts from unrelated channels.

References: [kernel powercap/RAPL](https://www.kernel.org/doc/html/latest/power/powercap/powercap.html),
[kernel coretemp](https://www.kernel.org/doc/html/latest/hwmon/coretemp.html),
[sysinfo native Apple sensor implementation](https://github.com/GuillaumeGomez/sysinfo/tree/v0.36.1/src/unix/apple/macos/component),
[Netdata macOS sensor sources and privilege requirements](https://learn.netdata.cloud/docs/collecting-metrics/collectors/operating-systems/macos).

On computers the thread sidebar ends with the conversation's device name and,
below it, the compact monitor; it replaces the sidebar tagline and is not on the
icon rail. Phones show it in the top bar (status-only or classic). Opening it shows the sample
age and platform beside the title, then one row per resource (CPU, memory with
swap, each GPU, container limits): an icon, the value and a meter colored from
green to red by load, with temperature and power as small chips. The CPU row
expands into a usage chart with a 0–100% scale and the current reading, and a
per-core chart grid, drawn from about the last 30 samples the page has polled. A failed or stale sample replaces button
percentages with dashes; the details retain the last sample with its age. The
topbar meter samples every 15 seconds and the open dialog every 5 seconds; hidden
browser tabs pause polling and sample again on return. Older Supervisors display
an update instruction instead of fabricated zeroes.

Validation covers Linux native samples against `/proc/stat` and `/proc/meminfo`,
concurrent reader caching, the isolated HTTP endpoint, relay scope restrictions,
and Windows/macOS/NVIDIA provider fixtures. Browser regressions cover both desktop
and mobile (including 320px width), details, keyboard dismissal and stale samples.
Sensor availability on real hardware remains conditional on its drivers and access.

## Linux thread memory warnings

The Supervisor checks Linux memory counters every three seconds even with
the dashboard closed. When usage could cross the warning threshold, it groups
host process trees by the thread that launched each guardian. It checks the
guardian PID and start time against its launch receipt. A shared harness
counts toward its launching thread. Processes outside these trees, including
workloads launched by a separate Docker daemon, are outside this check.

If a thread exceeds half of physical RAM (`MemTotal`, excluding swap), its
agent receives the estimated usage, total and percentage. Large trees use
proportional resident memory (PSS) where readable and RSS otherwise. A running
agent receives a system message during its turn when the harness supports
steering. Otherwise the warning goes to the thread inbox. Closed threads
stay closed. Another warning requires usage to fall to 45% or below first.
This check imposes no memory cap and stops no commands.

The managed systemd user service uses `OOMPolicy=continue` so that systemd
does not stop the service when the kernel kills a child for lack of memory.
With cgroup v2 memory delegation the Supervisor and guarded workloads run
in separate subgroups. Linux guardians also try to raise the launched command's
`oom_score_adj` by 100 (at most 1000), making it a more likely target than
the Supervisor. A system-wide shortage can still kill the Supervisor or
develop faster than an agent can respond.

## Harness memory

The memory row expands, like the CPU row, into the memory of loaded harnesses.
Only an expanded row reads `GET /api/device/processes` (the same owner and
device-scoped access as the metrics, with the relay device prefix). It refreshes
every 3 seconds while expanded, and immediately on `thread.runtime.loaded` and
`thread.runtime.released` events from the page's socket. A Supervisor without
the endpoint (404) leaves the memory row a plain reading.

The first line shows the Supervisor's total and, beside it, the harness total;
an info mark's tooltip names the measure (`metric`: Linux PSS with an RSS
fallback, macOS physical footprint, Windows private working set). A notice
appears when the loaded-thread or harness-memory limit is exceeded. A gear at
the right opens Settings → Resources.

Each loaded thread has one row: its harness, title, state and memory. The state
is Running, another busy reason (awaiting a reply, queued input, background
task, subagent, goal), Viewing while a page displays it, or idle minutes since
its last activity. Expanding a row lists its processes by role (adapter, agent,
bridge, MCP, tool) with their memory; a row marked ⇄ shares a process with
other threads, which end with it. Other Supervisor child processes are listed
under a collapsed group.

**End** calls `POST /api/threads/{id}/release`. A settled thread is released
directly. A busy thread, or one that answers 409 because a turn has started,
first asks for confirmation and then sends `{"interrupt": true}`. The harness
loads again the next time the thread is used.

Settings → Resources holds the release policy from
`GET`/`PUT /api/harness-resources/settings`: idle release minutes (1–1440,
default 10), a loaded-thread limit (1–200) and a harness memory limit entered in
GiB (at least 0.25 GiB, sent as bytes). Each can be turned off; the limits are
off by default. The form rejects values outside these ranges before saving.

# Turn progress indicator

Running turns retain three animated dots. `Last progress · Ns ago` shows the age
of the last received text, plan, tool, context, subagent, request or turn/usage
event for that turn. Socket pings, polling, expanding history and rerendering do
not reset it. Initial/reloaded views fall back to recorded activity timestamps.
Silence does not itself mark a turn stuck or finished; known background agents
continue to have their own explicit status.
