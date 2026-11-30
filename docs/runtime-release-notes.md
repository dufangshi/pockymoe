Complete costs and per-model speed in usage statistics, Update all on the devices page, and terminals that no longer lose output.

**New**

- **Interactive chart legends.** Hovering or focusing a legend item or chart series highlights that series across every chart on the Devices statistics page (stacked usage bars, cache-hit trend, activity, device usage, and distribution donut), and clicking toggles series visibility for the session with full keyboard support.
- **Terminal details.** The terminal's ⋯ menu has Details: bytes the device read from the terminal against bytes delivered to this browser, output dropped while behind, and a Reconnect button. If a command prints nothing, the two numbers tell whether the shell wrote anything.
- **Update all online devices.** The Devices page header shows **Update all (N)** when owned online devices have a newer Supervisor release (or stays disabled with a reason when none are eligible). A confirmation dialog checks each online device first, lists `current → latest` versions, flags running turns that will pause and resume, lets you untick devices, and lists devices that cannot be updated with why. Updates run two at a time with the browser's current/local connection last, survive restart reconnects, show inline progress on each card and in a summary, and mark a device done only once it reports the new running version.

**Changed**

- **One model usage table.** Output speed moves directly into the By model breakdown table, and the duplicate Efficiency by model table at the bottom is removed. Expanding any model row shows first-token time, prefill and decode speeds where recorded, measured versus excluded turns and requests (sub-agents, tools, untrusted samples), and the measurement method.

**Fixed**

- Claude scheduled turns recovered from session transcripts now record pricing keys, price estimates, and subagent usage the same way live turns do, and older turns with missing pricing keys resolve against the current catalog on read instead of marking known model costs incomplete (`≥`).
- Turns recorded under a model picker alias (such as `fable`, `opus`, `sonnet`, `haiku`, `mythos`, or `default`) now roll up under the concrete model reported in the same turn or session instead of creating a stray alias row, and turns stopped by the owner before any output are counted as stopped rather than failed in the success rate.
- Cache-hit trend lines no longer show colliding inline end labels or clip the side summary table at medium widths, keep gaps where input is zero, and mark low-sample buckets hollow with sample counts in the readout; stacked bar legends wrap cleanly and list what "Other" contains; the older-device notice collapses to one line with a disclosure and update links; KPI tiles hide noisy percentage deltas on near-zero baselines and show "New" when the prior window had no activity.
- Heavy output in one terminal could make another terminal skip output without a trace. Each terminal now has its own stream, and a terminal that falls behind reconnects and replays instead of showing a gap.
- A terminal reopened after a full-screen program had reset it could come back in the wrong screen mode.

Update a device from Settings → Check/Update.
